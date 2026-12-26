//! Addresses: where an image is sent, and whether what comes back is a link to share.

/// An address of the web, in the pieces that matter here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address<'a> {
    is_https: bool,
    /// With the port, and without a user or a password.
    pub host: &'a str,
    path: &'a str,
}

impl<'a> Address<'a> {
    pub fn parse(text: &'a str) -> Option<Self> {
        if text.contains(|c: char| c.is_control() || c.is_whitespace()) {
            return None;
        }
        let (scheme, rest) = text.split_once("://")?;
        let is_https = scheme.eq_ignore_ascii_case("https");
        if !is_https && !scheme.eq_ignore_ascii_case("http") {
            return None;
        }
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, rest) = rest.split_at(end);
        let host = authority.rsplit('@').next()?;
        if host.is_empty() || host.starts_with(':') {
            return None;
        }
        let path = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
        Some(Self {
            is_https,
            host,
            path,
        })
    }

    fn root(&self) -> String {
        let scheme = if self.is_https { "https" } else { "http" };
        format!("{scheme}://{}", self.host)
    }

    /// Without what else may be in it, such as a password or a signature.
    pub fn bare(&self) -> String {
        format!("{}{}", self.root(), self.path)
    }

    /// The link that a server at this address gave, whole. It may leave out what goes without
    /// saying. Fails when it is not one to share.
    pub fn link(&self, given: &str) -> Result<String, String> {
        let given = given.trim();
        let begins_with_scheme = given
            .split_once("://")
            .is_some_and(|(scheme, _)| !scheme.contains(['/', '?', '#']));
        let whole = if begins_with_scheme {
            given.to_string()
        } else if given.starts_with("//") {
            let scheme = if self.is_https { "https:" } else { "http:" };
            format!("{scheme}{given}")
        } else if given.starts_with('/') {
            format!("{}{given}", self.root())
        } else {
            let folder = &self.path[..self.path.rfind('/').map_or(0, |at| at + 1)];
            let folder = if folder.is_empty() { "/" } else { folder };
            format!("{}{folder}{given}", self.root())
        };
        match Address::parse(&whole) {
            Some(link) if link.is_https || !self.is_https => Ok(whole),
            Some(_) => Err(format!(
                "{} gave a link without https, which is not copied: {whole}",
                self.host
            )),
            None => {
                let given: String = given.chars().filter(|c| !c.is_control()).take(80).collect();
                Err(format!("{} gave “{given}”, which is no link", self.host))
            }
        }
    }
}

/// Whether `text` is an address and nothing else.
pub fn is_link(text: &str) -> bool {
    Address::parse(text).is_some()
}

/// The first link in `text`, without what the text around it adds to it.
pub fn first_link(text: &str) -> Option<&str> {
    text.split(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>'))
        .filter_map(|word| {
            let start = [word.find("https://"), word.find("http://")];
            word.get(start.into_iter().flatten().min()?..)
        })
        .map(|link| link.trim_end_matches(['.', ',', ';', ':', '!', ')', ']', '\'']))
        .find(|link| is_link(link))
}

/// `name` as one piece of an address, whatever is in it.
pub fn encoded(name: &str) -> String {
    let mut encoded = String::new();
    for &byte in name.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(char::from(byte));
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_address_is_a_link() {
        for link in [
            "https://0x0.st/abc.png",
            "HTTPS://I.example/a?b=c#d",
            "http://localhost:8080",
            "https://cdn.example/ñ.png",
        ] {
            assert!(is_link(link), "{link}");
        }
        for text in [
            "",
            "https://",
            "https:///x",
            "https://:80/x",
            "https://user@/x",
            "ftp://x/y",
            "javascript://x",
            "file:///etc/passwd",
            "https://x/y z",
            "https://x/y\nrm -rf ~",
            "see https://x/y",
        ] {
            assert!(!is_link(text), "{text}");
        }
    }

    #[test]
    fn a_link_is_whole_and_safe_to_share() {
        let server = Address::parse("https://me:pw@img.example:81/api/up?key=1#x").unwrap();
        assert_eq!(server.host, "img.example:81");
        assert_eq!(server.bare(), "https://img.example:81/api/up");
        for (given, link) in [
            ("https://cdn.example/x.png", "https://cdn.example/x.png"),
            (" /i/x.png\n", "https://img.example:81/i/x.png"),
            ("//cdn.example/x", "https://cdn.example/x"),
            ("x.png", "https://img.example:81/api/x.png"),
            ("/v?of=http://x", "https://img.example:81/v?of=http://x"),
        ] {
            assert_eq!(server.link(given).as_deref(), Ok(link), "{given}");
        }
        let refused = |given| server.link(given).unwrap_err();
        assert_eq!(
            refused("http://cdn.example/x"),
            "img.example:81 gave a link without https, which is not copied: http://cdn.example/x"
        );
        assert_eq!(
            refused("https://cdn/x.png\nrm -rf ~"),
            "img.example:81 gave “https://cdn/x.pngrm -rf ~”, which is no link"
        );
        assert!(server.link("javascript://x").is_err());

        let here = Address::parse("http://localhost:8080").unwrap();
        assert_eq!(here.link("x").unwrap(), "http://localhost:8080/x");
        assert!(here.link("http://localhost:8080/x").is_ok());
    }

    #[test]
    fn a_link_is_found_in_what_a_program_says() {
        for (text, link) in [
            ("https://x.example/a.png\n", Some("https://x.example/a.png")),
            (
                "Uploaded to <http://x.example/a?b=1>.\nDelete: https://x.example/d",
                Some("http://x.example/a?b=1"),
            ),
            ("{\"url\":\"https://x/a\"}", Some("https://x/a")),
            ("(see https://x/a).", Some("https://x/a")),
            ("url=https://x/a", Some("https://x/a")),
            ("https:// is missing, https://x", Some("https://x")),
            ("done", None),
            ("", None),
        ] {
            assert_eq!(first_link(text), link, "{text}");
        }
    }

    #[test]
    fn a_name_is_one_piece_of_an_address() {
        assert_eq!(encoded("2026-12-25_10.png"), "2026-12-25_10.png");
        assert_eq!(encoded("my shot #1?.png"), "my%20shot%20%231%3F.png");
        assert_eq!(encoded("a/b{c}[1]"), "a%2Fb%7Bc%7D%5B1%5D");
        assert_eq!(encoded("ñ日"), "%C3%B1%E6%97%A5");
    }
}
