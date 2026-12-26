//! File names for saved captures and recordings: a date template filled in, made safe for the
//! file system, and numbered when the name is taken.

use std::fmt::{Display, Write as _};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, TimeZone};

/// Template used when the configured one gives no usable name.
pub const DEFAULT_TEMPLATE: &str = "%Y-%m-%d_%H-%M-%S";

/// Longest folder or file name, in bytes. File systems stop at 255; the rest is room for a
/// number, the extension and the temporary name a save goes through.
const MAX_PART: usize = 200;

/// Why `template` cannot be used, in words for the person who wrote it.
pub fn template_problem(template: &str) -> Option<&'static str> {
    if filled_in(template, &DateTime::UNIX_EPOCH).is_none() {
        return Some("it has a % code that does not exist (write %% for a percent sign)");
    }
    if safe_parts(template).is_empty() {
        return Some("it leaves the file without a name");
    }
    None
}

/// Fill in `template` for `now`. A `/` makes sub-folders. The result is always relative and never
/// climbs out of the folder it is joined to.
pub fn render_template(template: &str, now: DateTime<Local>) -> PathBuf {
    let parts = safe_parts(&filled_in(template, &now).unwrap_or_default());
    if parts.is_empty() {
        return PathBuf::from(now.format(DEFAULT_TEMPLATE).to_string());
    }
    parts.iter().collect()
}

/// `None` when there is a code in `template` that stands for nothing.
fn filled_in<Tz: TimeZone<Offset: Display>>(template: &str, now: &DateTime<Tz>) -> Option<String> {
    let mut name = String::new();
    write!(name, "{}", now.format(template)).ok()?;
    Some(name)
}

/// `path` itself for `n` = 1, then `name (2).png`, `name (3).png`...
pub fn numbered(path: &Path, n: u32) -> PathBuf {
    if n <= 1 {
        return path.to_path_buf();
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = match path.extension() {
        Some(ext) => format!("{stem} ({n}).{}", ext.to_string_lossy()),
        None => format!("{stem} ({n})"),
    };
    path.with_file_name(name)
}

fn safe_parts(name: &str) -> Vec<String> {
    name.split('/').filter_map(safe_part).collect()
}

/// One folder or file name with everything a file system could refuse taken out, or `None` when
/// nothing is left or it only means "here" or "one up".
fn safe_part(raw: &str) -> Option<String> {
    let mut part: String = raw
        .chars()
        .map(|c| if is_allowed(c) { c } else { '-' })
        .collect();
    if part.len() > MAX_PART {
        let end = (0..=MAX_PART)
            .rev()
            .find(|&i| part.is_char_boundary(i))
            .unwrap_or(0);
        part.truncate(end);
    }
    let part = part.trim();
    // Windows drops trailing dots, and elsewhere `.` and `..` are not names.
    let part = if cfg!(windows) {
        part.trim_end_matches(['.', ' '])
    } else {
        part
    };
    if part.chars().all(|c| c == '.') {
        return None;
    }
    if cfg!(windows) && is_reserved_on_windows(part) {
        return Some(format!("_{part}"));
    }
    Some(part.to_string())
}

fn is_allowed(c: char) -> bool {
    !c.is_control()
        && !(cfg!(windows) && matches!(c, '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*'))
}

fn is_reserved_on_windows(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).trim_end();
    let numbered = |prefix: &str| {
        stem.len() == 4
            && stem
                .get(..3)
                .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
            && matches!(stem.as_bytes()[3], b'1'..=b'9')
    };
    ["con", "prn", "aux", "nul"]
        .iter()
        .any(|n| stem.eq_ignore_ascii_case(n))
        || numbered("com")
        || numbered("lpt")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noon() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, 25, 12, 0, 9).unwrap()
    }

    fn rendered(template: &str) -> String {
        render_template(template, noon())
            .to_string_lossy()
            .replace('\\', "/")
    }

    #[test]
    fn templates_fill_in_dates_and_make_folders() {
        assert_eq!(rendered(DEFAULT_TEMPLATE), "2026-12-25_12-00-09");
        assert_eq!(rendered("%Y/%m/Capture %d"), "2026/12/Capture 25");
        assert_eq!(rendered("100%% sure"), "100% sure");
    }

    #[test]
    fn unusable_templates_fall_back_to_the_default_name() {
        for bad in ["100%", "%Q", "%Y-%", "%Y%#z", "", "   ", "..", "/", "./.."] {
            assert!(
                template_problem(bad).is_some(),
                "{bad:?} should be reported"
            );
            assert_eq!(rendered(bad), "2026-12-25_12-00-09", "{bad:?}");
        }
        assert_eq!(template_problem(DEFAULT_TEMPLATE), None);
    }

    #[test]
    fn names_stay_inside_the_save_folder() {
        assert_eq!(rendered("../../etc/%Y"), "etc/2026");
        assert_eq!(rendered("/etc/shot"), "etc/shot");
        assert_eq!(rendered("a/./b"), "a/b");
        assert!(!rendered("shot\u{0}\n%Y").contains(['\u{0}', '\n']));
    }

    #[test]
    fn long_names_are_cut_between_characters() {
        let name = rendered(&"ñ".repeat(400));
        assert!(
            name.len() <= MAX_PART && name.chars().all(|c| c == 'ñ'),
            "{} bytes",
            name.len()
        );
    }

    #[test]
    fn taken_names_are_numbered_before_the_extension() {
        let path = Path::new("/shots/2026.12.25.png");
        assert_eq!(numbered(path, 1), path);
        assert_eq!(numbered(path, 2), Path::new("/shots/2026.12.25 (2).png"));
        assert_eq!(
            numbered(Path::new("/shots/notes"), 3),
            Path::new("/shots/notes (3)")
        );
    }

    #[test]
    fn device_names_are_only_a_concern_on_windows() {
        assert!(is_reserved_on_windows("CON") && is_reserved_on_windows("lpt1.txt"));
        assert!(!is_reserved_on_windows("console") && !is_reserved_on_windows("com0"));
        assert_eq!(rendered("con"), if cfg!(windows) { "_con" } else { "con" });
        assert_eq!(
            rendered("%H:%M"),
            if cfg!(windows) { "12-00" } else { "12:00" }
        );
    }
}
