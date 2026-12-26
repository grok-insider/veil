//! `$NAME` in the configuration, for what is better kept out of it.

use std::ffi::OsString;

/// `text` with what `variable` says in the place of every `$NAME` and `${NAME}`.
pub fn fill(text: &str, variable: impl Fn(&str) -> Option<OsString>) -> Result<OsString, String> {
    let mut filled = OsString::new();
    let mut left = text;
    while let Some((before, after)) = left.split_once('$') {
        filled.push(before);
        let (name, after) = match after.strip_prefix('{') {
            Some(braced) => braced
                .split_once('}')
                .ok_or_else(|| format!("there is a {{ without its }} in {text}"))?,
            None => after.split_at(
                after
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .unwrap_or(after.len()),
            ),
        };
        if name.is_empty() {
            filled.push("$");
        } else {
            filled.push(variable(name).ok_or_else(|| format!("nothing says what ${name} is"))?);
        }
        left = after;
    }
    filled.push(left);
    Ok(filled)
}

/// Whether `name` can be the name of a variable of the environment.
pub fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_put_in_their_place() {
        let filled = |text: &str| {
            fill(text, |name| match name {
                "KEY" => Some("s3cr3t".into()),
                "KEY_2" => Some("other".into()),
                "NONE" => Some("".into()),
                _ => None,
            })
            .map(|filled| filled.into_string().unwrap())
        };
        for (text, wanted) in [
            ("", ""),
            ("plain", "plain"),
            ("$KEY", "s3cr3t"),
            ("Token $KEY!", "Token s3cr3t!"),
            ("$KEY_2/$KEY", "other/s3cr3t"),
            ("${KEY}_2", "s3cr3t_2"),
            ("a$NONE b", "a b"),
            ("costs 5$ or $ 6", "costs 5$ or $ 6"),
            ("ñ$KEY日本", "ñs3cr3t日本"),
        ] {
            assert_eq!(filled(text).as_deref(), Ok(wanted), "{text}");
        }
        assert_eq!(filled("a $WHAT"), Err("nothing says what $WHAT is".into()));
        assert_eq!(
            filled("${KEY"),
            Err("there is a { without its } in ${KEY".into())
        );
    }

    #[test]
    fn a_name_is_not_a_value() {
        assert!(is_name("SHARE_KEY"));
        assert!(is_name("_x2"));
        for value in ["", "2KEY", "$KEY", "Bearer x", "sk-123", "ñ"] {
            assert!(!is_name(value), "{value}");
        }
    }
}
