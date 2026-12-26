//! Uploading a capture and finding out its link. Nothing is ever uploaded until that is set up.

mod curl;
mod link;
mod share;

use std::ffi::OsString;

use serde_json::Value;
use veil_core::{UploadConfig, UploadMethod, UploadProvider, variables};

use self::link::{Address, encoded, is_link};
use crate::PlatformError;
use crate::programs::Stop;

pub use self::link::first_link;

/// Earlier versions named this variable in every configuration they wrote, whether there was one or
/// not.
const ONCE_THE_DEFAULT: &str = "VEIL_UPLOAD_AUTH";

/// What is uploaded.
#[derive(Clone, Copy, Debug)]
pub struct Content<'a> {
    /// The name of the file it would be, without a folder.
    pub name: &'a str,
    pub mime: &'a str,
    pub bytes: &'a [u8],
}

/// Upload `content` the way `config` says and give back its link, unless `stop` calls it off. Not
/// for the UI thread.
pub fn upload(
    config: &UploadConfig,
    content: &Content<'_>,
    stop: &Stop,
) -> Result<String, PlatformError> {
    let server = Server {
        config,
        variable: &|name| std::env::var_os(name),
        send: &|host, request| curl::send("curl", host, request, stop),
    };
    server.upload(content).map_err(PlatformError::Upload)
}

/// The server `config` uploads to, when it says so.
pub fn server_name(config: &UploadConfig) -> Option<&str> {
    Address::parse(config.endpoint.trim()).map(|address| address.host)
}

/// A question to a server.
struct Request<'a> {
    address: String,
    way: Way,
    headers: Vec<(String, String)>,
    name: &'a str,
    mime: &'a str,
    body: &'a [u8],
}

/// How the body goes.
#[derive(Debug, PartialEq, Eq)]
enum Way {
    Put,
    Post,
    /// In that field of a form.
    Form(String),
}

#[derive(Clone, Debug, Default)]
struct Answer {
    status: u16,
    /// Where it sends whoever asks, in place of an answer.
    redirect: String,
    /// Where it put what it took.
    location: String,
    body: String,
}

/// Whoever takes the image, and how to get at it.
struct Server<'a> {
    config: &'a UploadConfig,
    /// What a variable of the environment says.
    variable: &'a dyn Fn(&str) -> Option<OsString>,
    /// Asks the server of that name.
    send: &'a dyn Fn(&str, &Request<'_>) -> Result<Answer, String>,
}

impl Server<'_> {
    fn upload(&self, content: &Content<'_>) -> Result<String, String> {
        if !self.config.enabled {
            return Err("uploading is turned off in the settings".into());
        }
        match self.config.provider {
            UploadProvider::Generic => self.upload_plainly(content),
            UploadProvider::FabrialsCloud => share::upload(self, content),
        }
    }

    fn upload_plainly(&self, content: &Content<'_>) -> Result<String, String> {
        let config = self.config;
        let field = config.form_field.trim();
        let way = match config.method {
            _ if !field.is_empty() => Way::Form(field.into()),
            UploadMethod::Put => Way::Put,
            UploadMethod::Post => Way::Post,
        };
        let is_put = way == Way::Put;
        let address = target(self.endpoint()?, is_put, content.name);
        let server = self.address(&address)?;
        let mut headers = Vec::new();
        if let Some(value) = self.authorization()? {
            headers.push(("Authorization".into(), value));
        }
        for header in &config.headers {
            let (name, value) = header
                .split_once(':')
                .ok_or("a header looks like X-Api-Key: $SHARE_KEY")?;
            let value = variables::fill(value.trim(), self.variable)?;
            headers.push((name.trim().into(), sendable(name.trim(), &value)?));
        }
        let answer = (self.send)(
            server.host,
            &Request {
                address: address.clone(),
                way,
                headers,
                name: content.name,
                mime: content.mime,
                body: content.bytes,
            },
        )?;
        self.link_in(&answer, &server, content.name, is_put)
    }

    fn endpoint(&self) -> Result<&str, String> {
        match self.config.endpoint.trim() {
            "" => Err("there is no address to upload to: write it in the settings".into()),
            endpoint => Ok(endpoint),
        }
    }

    fn address<'t>(&self, text: &'t str) -> Result<Address<'t>, String> {
        Address::parse(text).ok_or_else(|| {
            "the address to upload to is not right: it looks like https://example.com/upload".into()
        })
    }

    /// The value of the `Authorization` header, when the configuration names a variable with it.
    fn authorization(&self) -> Result<Option<String>, String> {
        let name = self.config.auth_header_env.trim();
        if name.is_empty() {
            return Ok(None);
        }
        let value = (self.variable)(name).unwrap_or_default();
        let value = sendable(&format!("${name}"), &value)?;
        if value.is_empty() {
            if name == ONCE_THE_DEFAULT {
                return Ok(None);
            }
            return Err(format!(
                "there is nothing in ${name}: set it where Veil is started, or take it out of the \
                 settings"
            ));
        }
        Ok(Some(value))
    }

    /// The link to what the server took.
    fn link_in(
        &self,
        answer: &Answer,
        server: &Address<'_>,
        name: &str,
        is_put: bool,
    ) -> Result<String, String> {
        check(answer, server.host)?;
        let field = self.config.response_url_field.trim();
        if let Some(link) = told(&answer.body, field) {
            return server.link(&link);
        }
        if answer.status == 201 && !answer.location.is_empty() {
            return server.link(&answer.location);
        }
        let is_page = {
            let start: String = answer.body.chars().take(14).collect();
            let start = start.to_ascii_lowercase();
            start.starts_with("<!doctype html") || start.starts_with("<html")
        };
        if is_page {
            return Err(format!(
                "{} answered with a web page and not with a link: look at the address and the token",
                server.host
            ));
        }
        let public = self.config.public_base_url.trim().trim_end_matches('/');
        if !public.is_empty() {
            return server.link(&format!("{public}/{}", encoded(name)));
        }
        // It is where it was put.
        if is_put && answer.body.is_empty() {
            return Ok(server.bare());
        }
        Err(format!(
            "{} took it and gave no link: say in the settings where its answer has it, or where \
             its images are",
            server.host
        ))
    }
}

/// Where an image of that name goes.
fn target(endpoint: &str, is_put: bool, name: &str) -> String {
    const NAME: &str = "{filename}";
    if endpoint.contains(NAME) || !is_put {
        return endpoint.replace(NAME, &encoded(name));
    }
    let end = endpoint.find(['?', '#']).unwrap_or(endpoint.len());
    let (folder, rest) = endpoint.split_at(end);
    format!("{}/{}{rest}", folder.trim_end_matches('/'), encoded(name))
}

/// `value` when it can be the value of a header.
fn sendable(name: &str, value: &std::ffi::OsStr) -> Result<String, String> {
    value
        .to_str()
        .map(str::trim)
        .filter(|value| value.chars().all(|c| c == ' ' || c.is_ascii_graphic()))
        .map(Into::into)
        .ok_or_else(|| format!("{name} has characters that cannot be sent: write it anew"))
}

/// The link in `body`, at `field` when that is JSON, or on its own.
fn told(body: &str, field: &str) -> Option<String> {
    let Ok(json) = serde_json::from_str::<Value>(body) else {
        return is_link(body).then(|| body.into());
    };
    let found = field
        .split('.')
        .try_fold(&json, |inside, step| match inside {
            Value::Array(list) => list.get(step.parse::<usize>().ok()?),
            inside => inside.get(step),
        });
    let link = json.as_str().or_else(|| found?.as_str())?;
    (!link.trim().is_empty()).then(|| link.into())
}

/// Fails with the reason when the server did not take it.
fn check(answer: &Answer, host: &str) -> Result<(), String> {
    let why = match answer.status {
        200..=299 => return Ok(()),
        300..=399 if !answer.redirect.is_empty() => {
            return Err(format!(
                "{host} takes no images here and points to {}: write the right address in the \
                 settings",
                answer.redirect
            ));
        }
        401 | 403 => format!("{host} did not let Veil in: look at the token"),
        404 | 405 => format!("{host} takes no images at that address"),
        413 => format!("it is too large for {host}"),
        429 => format!("{host} wants no more for now: try later"),
        _ => format!("{host} could not take it"),
    };
    let told = in_its_words(&answer.body).unwrap_or_else(|| format!("error {}", answer.status));
    Err(format!("{why} ({told})"))
}

/// What the server says about it, when that is for people.
fn in_its_words(body: &str) -> Option<String> {
    let json = serde_json::from_str::<Value>(body).ok();
    let words = match &json {
        Some(json) => ["message", "error", "detail"]
            .iter()
            .filter_map(|key| json.get(key))
            .find_map(|value| value.as_str().or_else(|| value.get("message")?.as_str()))?,
        None if body.starts_with('<') => return None,
        None => body.lines().next()?,
    };
    let words: String = words
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();
    let words = words.trim().trim_end_matches('.');
    (!words.is_empty()).then(|| words.into())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const CONTENT: Content<'_> = Content {
        name: "my shot #1.png",
        mime: "image/png",
        bytes: b"PNG",
    };

    fn config(endpoint: &str) -> UploadConfig {
        UploadConfig {
            enabled: true,
            endpoint: endpoint.into(),
            ..UploadConfig::default()
        }
    }

    fn variable(name: &str) -> Option<OsString> {
        match name {
            "TOKEN" => Some("Bearer s3cr3t".into()),
            "KEY" => Some("k-1\n".into()),
            "BROKEN" => Some("x\r\nHost: evil".into()),
            "EMPTY" => Some("".into()),
            _ => None,
        }
    }

    /// What was asked of a server that answers `answer`, and the link that came of it.
    fn asked(config: &UploadConfig, answer: Answer) -> (Vec<String>, Result<String, String>) {
        let heard = RefCell::new(Vec::new());
        let server = Server {
            config,
            variable: &variable,
            send: &|_, request| {
                let headers = request.headers.iter();
                let headers = headers.map(|(name, value)| format!("{name}: {value}"));
                let mut heard = heard.borrow_mut();
                heard.push(format!("{:?} {}", request.way, request.address));
                heard.extend(headers);
                Ok(answer.clone())
            },
        };
        let link = server.upload(&CONTENT);
        (heard.into_inner(), link)
    }

    fn answer(status: u16, body: &str) -> Answer {
        Answer {
            status,
            body: body.into(),
            ..Answer::default()
        }
    }

    #[test]
    fn a_link_is_copied_only_when_the_server_gave_one() {
        let refused = |reason: &str| Err::<&str, _>(reason.to_string());
        let no_link = "img.example took it and gave no link: say in the settings where its answer \
                       has it, or where its images are";
        for (field, answer, link) in [
            (
                "url",
                answer(200, "https://0x0.st/abc.png"),
                Ok("https://0x0.st/abc.png"),
            ),
            (
                "url",
                answer(200, r#"{"url":"https://cdn/x.png"}"#),
                Ok("https://cdn/x.png"),
            ),
            (
                "data.link",
                answer(200, r#"{"data":{"link":"https://i.imgur.com/x.png"}}"#),
                Ok("https://i.imgur.com/x.png"),
            ),
            (
                "files.0.url",
                answer(200, r#"{"files":[{"url":"https://cdn/x.png"}]}"#),
                Ok("https://cdn/x.png"),
            ),
            (
                "url",
                answer(200, r#""https://cdn/x.png""#),
                Ok("https://cdn/x.png"),
            ),
            (
                "url",
                answer(200, r#"{"url":"/i/x.png"}"#),
                Ok("https://img.example/i/x.png"),
            ),
            (
                "url",
                Answer {
                    location: "https://cdn/created.png".into(),
                    ..answer(201, "")
                },
                Ok("https://cdn/created.png"),
            ),
            ("url", answer(204, ""), refused(no_link)),
            ("url", answer(200, r#"{"ok":true}"#), refused(no_link)),
            ("url", answer(200, r#"{"url":42}"#), refused(no_link)),
            ("url", answer(200, r#"{"url":""}"#), refused(no_link)),
            ("url", answer(200, "stored"), refused(no_link)),
            (
                "url",
                answer(200, r#"{"url":"https://cdn/x.png\nrm -rf ~"}"#),
                refused("img.example gave “https://cdn/x.pngrm -rf ~”, which is no link"),
            ),
            (
                "url",
                answer(200, "<!DOCTYPE html><title>Login</title>"),
                refused(
                    "img.example answered with a web page and not with a link: look at the \
                     address and the token",
                ),
            ),
            (
                "url",
                Answer {
                    redirect: "https://cdn.example/new".into(),
                    ..answer(301, "")
                },
                refused(
                    "img.example takes no images here and points to https://cdn.example/new: \
                     write the right address in the settings",
                ),
            ),
            (
                "url",
                answer(
                    401,
                    r#"{"code":"INVALID_TOKEN","message":"token expired."}"#,
                ),
                refused("img.example did not let Veil in: look at the token (token expired)"),
            ),
            (
                "url",
                answer(500, r#"{"error":{"message":"boom"}}"#),
                refused("img.example could not take it (boom)"),
            ),
            (
                "url",
                answer(404, "<html>not found</html>"),
                refused("img.example takes no images at that address (error 404)"),
            ),
            (
                "url",
                answer(413, "too big\nreally"),
                refused("it is too large for img.example (too big)"),
            ),
        ] {
            let config = UploadConfig {
                method: UploadMethod::Post,
                response_url_field: field.into(),
                ..config("https://img.example/up")
            };
            let (_, found) = asked(&config, answer);
            assert_eq!(found.as_deref().map_err(Clone::clone), link);
        }
    }

    #[test]
    fn what_is_put_at_an_address_is_there() {
        for (endpoint, asked_for, link) in [
            (
                "https://me:pw@s3.example/shots/?sig=abc",
                "https://me:pw@s3.example/shots/my%20shot%20%231.png?sig=abc",
                "https://s3.example/shots/my%20shot%20%231.png",
            ),
            (
                "http://localhost:9000/{filename}",
                "http://localhost:9000/my%20shot%20%231.png",
                "http://localhost:9000/my%20shot%20%231.png",
            ),
        ] {
            let (heard, found) = asked(&config(endpoint), answer(200, ""));
            assert_eq!(heard, [format!("Put {asked_for}")]);
            assert_eq!(found.as_deref(), Ok(link));
        }
        let elsewhere = UploadConfig {
            public_base_url: "https://cdn.example/i/".into(),
            ..config("https://s3.example/shots")
        };
        let (_, found) = asked(&elsewhere, answer(200, ""));
        assert_eq!(found.unwrap(), "https://cdn.example/i/my%20shot%20%231.png");
        // Whatever took it, it was not the server.
        let (_, found) = asked(
            &elsewhere,
            answer(200, "<html>Welcome to this hotel</html>"),
        );
        assert!(found.is_err());
    }

    #[test]
    fn secrets_come_from_the_environment_or_nothing_is_sent() {
        let mut config = config("https://img.example/up?name={filename}");
        config.form_field = "file".into();
        config.auth_header_env = "TOKEN".into();
        config.headers = vec!["X-Api-Key: $KEY".into(), "X-Album:7".into()];
        let (heard, _) = asked(&config, answer(200, ""));
        assert_eq!(
            heard,
            [
                "Form(\"file\") https://img.example/up?name=my%20shot%20%231.png",
                "Authorization: Bearer s3cr3t",
                "X-Api-Key: k-1",
                "X-Album: 7",
            ]
        );

        config.auth_header_env = ONCE_THE_DEFAULT.into();
        let (heard, _) = asked(&config, answer(200, ""));
        assert!(
            heard.len() == 3 && !heard[1].starts_with("Authorization"),
            "{heard:?}"
        );

        for (token, header, reason) in [
            ("MISSING", "X: 1", "there is nothing in $MISSING: "),
            ("EMPTY", "X: 1", "there is nothing in $EMPTY: "),
            (
                "BROKEN",
                "X: 1",
                "$BROKEN has characters that cannot be sent",
            ),
            (
                "TOKEN",
                "X: $BROKEN",
                "X has characters that cannot be sent",
            ),
            ("TOKEN", "X: $MISSING", "nothing says what $MISSING is"),
        ] {
            config.auth_header_env = token.into();
            config.headers = vec![header.into()];
            let (heard, found) = asked(&config, answer(200, ""));
            assert!(heard.is_empty(), "{heard:?}");
            let told = found.unwrap_err();
            assert!(told.starts_with(reason), "{told}");
        }
    }

    #[test]
    fn nothing_is_sent_before_it_is_set_up() {
        for (config, reason) in [
            (
                UploadConfig::default(),
                "uploading is turned off in the settings",
            ),
            (
                config("  "),
                "there is no address to upload to: write it in the settings",
            ),
            (
                config("ftp://x/y"),
                "the address to upload to is not right: it looks like https://example.com/upload",
            ),
        ] {
            let (heard, found) = asked(&config, answer(200, ""));
            assert!(heard.is_empty());
            assert_eq!(found.unwrap_err(), reason);
        }
    }
}
