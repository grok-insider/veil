//! A program to run and what it is given, the way people write it in the configuration.

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::folders::from_home;

/// Stands for the path of the file a program is to work with.
const FILE: &str = "{file}";

/// Either a list, or one line that is cut into words as a shell would. No shell ever sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CommandLine {
    Line(String),
    Words(Vec<String>),
}

impl Default for CommandLine {
    fn default() -> Self {
        Self::Line(String::new())
    }
}

impl CommandLine {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Line(line) => line.trim().is_empty(),
            Self::Words(words) => words.is_empty(),
        }
    }

    /// The program and what it is given, or nothing when no program is named.
    pub fn words(&self) -> Result<Vec<String>, String> {
        match self {
            Self::Line(line) => split(line),
            Self::Words(words) => Ok(words.clone()),
        }
    }

    /// All of it in one line, to be shown and changed.
    pub fn as_line(&self) -> Cow<'_, str> {
        match self {
            Self::Line(line) => line.into(),
            Self::Words(words) => {
                let words: Vec<_> = words.iter().map(|word| quoted(word)).collect();
                words.join(" ").into()
            }
        }
    }

    /// Its words with `file` in the place of `{file}`, or at the end when it has none, and `home`
    /// in the place of a `~` at the beginning.
    pub fn with_file(&self, file: &Path, home: Option<&Path>) -> Result<Vec<OsString>, String> {
        let words = self.words()?;
        let named = words.iter().any(|word| word.contains(FILE));
        let filled = words.iter().map(|word| {
            let mut pieces = word.split(FILE);
            let mut filled = in_home(pieces.next().unwrap_or_default(), home);
            for piece in pieces {
                filled.push(file);
                filled.push(piece);
            }
            filled
        });
        let last = (!named && !words.is_empty()).then(|| file.into());
        Ok(filled.chain(last).collect())
    }

    /// Its words, with `home` in the place of a `~` at the beginning.
    pub fn in_home(&self, home: Option<&Path>) -> Result<Vec<OsString>, String> {
        let words = self.words()?;
        Ok(words.iter().map(|word| in_home(word, home)).collect())
    }
}

fn in_home(word: &str, home: Option<&Path>) -> OsString {
    from_home(word, home).into_os_string()
}

/// Cut `line` at its spaces, but for those between quotes or after a backslash.
fn split(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        // On Windows it is what separates folders.
        if c == '\\' && quote != Some('\'') && !cfg!(windows) {
            let next = chars.next().ok_or("there is nothing after the last \\")?;
            let word = word.get_or_insert_default();
            if quote.is_some() && !matches!(next, '"' | '\\' | '$' | '`') {
                word.push('\\');
            }
            word.push(next);
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && matches!(c, '"' | '\'') {
            quote = Some(c);
            word.get_or_insert_default();
        } else if quote.is_none() && c.is_whitespace() {
            words.extend(word.take());
        } else {
            word.get_or_insert_default().push(c);
        }
    }
    if let Some(quote) = quote {
        return Err(format!("there is a {quote} without its pair"));
    }
    words.extend(word);
    Ok(words)
}

/// `word` so that `split` gives it back.
fn quoted(word: &str) -> Cow<'_, str> {
    let is_plain = |c: char| c.is_alphanumeric() || "-_./:=@%+,{}~".contains(c);
    if !word.is_empty() && word.chars().all(is_plain) {
        return word.into();
    }
    if cfg!(windows) {
        return format!("\"{word}\"").into();
    }
    let mut quoted = String::from("\"");
    for c in word.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> CommandLine {
        CommandLine::Line(text.into())
    }

    #[test]
    fn a_line_is_cut_as_a_shell_would() {
        for (text, words) in [
            ("", &[][..]),
            ("   ", &[]),
            ("notify", &["notify"]),
            (" cp  -v\t{file} /tmp ", &["cp", "-v", "{file}", "/tmp"]),
            ("say 'My shot' \"is done\"", &["say", "My shot", "is done"]),
            ("a '' \"\" b", &["a", "", "", "b"]),
            ("a'b c'\"d e\"f", &["ab cd ef"]),
            ("say \"it's\"", &["say", "it's"]),
            // Nothing here means anything but itself.
            (
                "rm $HOME `x` $(y); z | w > v",
                &["rm", "$HOME", "`x`", "$(y);", "z", "|", "w", ">", "v"],
            ),
        ] {
            assert_eq!(line(text).words().unwrap(), words, "{text:?}");
        }
        assert_eq!(
            line("say 'My shot").words().unwrap_err(),
            "there is a ' without its pair"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn a_backslash_takes_the_meaning_from_what_follows() {
        assert_eq!(
            line(r#"/a\ b/run "x\"y\n" 'c\d'"#).words().unwrap(),
            ["/a b/run", r#"x"y\n"#, r"c\d"]
        );
        assert!(line(r"run \").words().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_backslash_separates_folders() {
        assert_eq!(
            line(r#""C:\My tools\run.exe" C:\new"#).words().unwrap(),
            [r"C:\My tools\run.exe", r"C:\new"]
        );
    }

    #[test]
    fn a_list_shown_as_a_line_says_the_same() {
        let words = ["/my tools/run", "--to={file}", "", "it's", "a & b"];
        let list = CommandLine::Words(words.map(String::from).to_vec());
        assert_eq!(line(&list.as_line()).words(), list.words());
        assert_eq!(line("cp  'a b'").as_line(), "cp  'a b'");
    }

    #[test]
    fn the_file_goes_where_it_is_asked_for_or_last() {
        let file = Path::new("/shots/my $(rm) \"shot\".png");
        let path = file.to_str().unwrap();
        let given = |text: &str| {
            let words = line(text)
                .with_file(file, Some(Path::new("/home/me")))
                .unwrap();
            words
                .into_iter()
                .map(|word| word.into_string().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(given("share"), ["share", path]);
        assert_eq!(given("cp {file} /tmp"), ["cp", path, "/tmp"]);
        assert_eq!(
            given("up 'f={file};type=png' {file}"),
            ["up", &format!("f={path};type=png"), path]
        );
        assert_eq!(given(""), [""; 0]);
        let home = Path::new("/home/me").join("bin/share");
        assert_eq!(
            given("~/bin/share a~b")[..2],
            [home.to_str().unwrap(), "a~b"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_text_stays_as_it_is() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let file = Path::new(std::ffi::OsStr::from_bytes(b"/shots/\xff.png"));
        let words = line("up --from={file}").with_file(file, None).unwrap();
        assert_eq!(words[1].clone().into_vec(), b"--from=/shots/\xff.png");
    }
}
