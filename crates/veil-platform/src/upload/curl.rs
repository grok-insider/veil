//! Talking to a server through curl.
//!
//! It reads what to do from its input, so that nothing secret is in the list of processes or on
//! disk.

use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use super::{Answer, Request, Way};
use crate::private_file::PrivateFile;
use crate::programs::{Run, RunError, Stop};

/// How long sending that much may take, however well it goes. The slowest line there is sends 10 kB
/// in a second.
fn limit(len: usize) -> Duration {
    Duration::from_secs(300 + len as u64 / 10_000)
}

/// An answer is a link and little else.
const LARGEST_ANSWER: usize = 1 << 20;

/// What to write after the body of the answer, each on a line of its own.
const AFTERWORD: &str = r#"write-out = "\n%{http_code}\n%{redirect_url}\n%header{location}""#;

pub fn send(
    curl: impl AsRef<OsStr>,
    host: &str,
    request: &Request<'_>,
    stop: &Stop,
) -> Result<Answer, String> {
    let file = PrivateFile::new(request.name, request.body)
        .map_err(|err| format!("the image could not be handed to curl: {err}"))?;
    let limit = limit(request.body.len());
    let said = Run::new(curl)
        // What curl does for the person at the prompt is not for this.
        .args(["--disable", "--config", "-"])
        .input(options(request, file.path())?.into_bytes())
        .limit(limit + Duration::from_secs(5))
        .at_most(LARGEST_ANSWER)
        .unless(stop)
        .output()
        .map_err(|err| explain(&err, host, limit))?;
    read_answer(&said).ok_or_else(|| format!("curl did not tell what {host} answered"))
}

fn options(request: &Request<'_>, file: &Path) -> Result<String, String> {
    let mut lines = vec![
        "silent".to_string(),
        "show-error".into(),
        // An address is an address, and not a pattern for many.
        "globoff".into(),
        r#"proto = "=http,https""#.into(),
        "connect-timeout = 10".into(),
        // A server that goes silent is given up, and so is one that lets out a byte now and then.
        "speed-limit = 100".into(),
        "speed-time = 30".into(),
        format!("max-time = {}", limit(request.body.len()).as_secs()),
        AFTERWORD.into(),
        format!("url = {}", quoted(&request.address)?),
    ];
    let file = file.to_string_lossy();
    lines.push(match &request.way {
        Way::Put => format!("upload-file = {}", quoted(&file)?),
        Way::Post => format!("data-binary = {}", quoted(&format!("@{file}"))?),
        Way::Form(field) => {
            let part = format!("{field}=@{};type={}", quoted(&file)?, request.mime);
            format!("form = {}", quoted(&part)?)
        }
    });
    // A form says what is in each of its parts.
    if !matches!(request.way, Way::Form(_)) {
        let mime = quoted(&format!("Content-Type: {}", request.mime))?;
        lines.push(format!("header = {mime}"));
    }
    for (name, value) in &request.headers {
        lines.push(format!("header = {}", quoted(&format!("{name}: {value}"))?));
    }
    lines.push(String::new());
    Ok(lines.join("\n"))
}

/// `text` as curl reads it in quotes. Whatever begins another line would be another option.
fn quoted(text: &str) -> Result<String, String> {
    if text.contains(char::is_control) {
        return Err("there is a line break where none can be".into());
    }
    Ok(format!(
        "\"{}\"",
        text.replace('\\', r"\\").replace('"', "\\\"")
    ))
}

fn read_answer(said: &[u8]) -> Option<Answer> {
    let mut pieces = said.rsplitn(4, |&byte| byte == b'\n');
    let mut line = || Some(String::from_utf8_lossy(pieces.next()?).trim().to_string());
    let (mut location, redirect, status) = (line()?, line()?, line()?);
    if location == "%header{location}" {
        // A curl from before 7.84, which does not know that and leaves it as it is.
        location.clear();
    }
    Some(Answer {
        status: status.parse().ok()?,
        redirect,
        location,
        body: String::from_utf8_lossy(pieces.next()?).trim().to_string(),
    })
}

/// What went wrong, in fewer and better words than those of curl.
fn explain(err: &RunError, host: &str, limit: Duration) -> String {
    let too_long = || {
        let minutes = limit.as_secs() / 60;
        format!("it took longer than {minutes} minutes to send it to {host}")
    };
    match err {
        RunError::Missing(_) => "curl is not installed: install it to upload captures".into(),
        RunError::TooMuch(_) => format!("{host} answered with far more than a link"),
        RunError::TooSlow { .. } => too_long(),
        RunError::Failed {
            code: Some(code),
            reason,
            ..
        } => match code {
            6 => format!("there is no server called {host}, or no connection to look for it"),
            7 => format!("nothing answers at {host}"),
            28 if reason.contains("Operation timed out") => too_long(),
            28 => format!("{host} stopped answering"),
            35 | 60 => format!(
                "the connection to {host} would not be safe: {}",
                bare(reason)
            ),
            _ => bare(reason).into(),
        },
        err => err.to_string(),
    }
}

/// `reason` without the number curl puts before it.
fn bare(reason: &str) -> &str {
    reason
        .strip_prefix("curl: (")
        .and_then(|rest| rest.split_once(") "))
        .map_or(reason, |(_, reason)| reason)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};
    use std::time::Instant;

    use super::*;
    #[cfg(unix)]
    use crate::fake::Fake;

    fn request(way: Way) -> Request<'static> {
        Request {
            address: r#"https://x/"a"\b"#.into(),
            way,
            headers: vec![("Authorization".into(), r#"Bearer s3"cr\et"#.into())],
            name: "my shot.png",
            mime: "image/png",
            body: b"PNG",
        }
    }

    /// Answers with what it was called with, what it was told and what is in the file.
    #[cfg(unix)]
    const CURL_LIKE: &str = r#"
        told=$(cat)
        file=$(printf '%s\n' "$told" | sed -n 's/^upload-file = "\(.*\)"$/\1/p')
        printf 'args: %s\n%s\nfile: %s\n200\n\n' "$*" "$told" "$(cat "$file")""#;

    #[cfg(unix)]
    #[test]
    fn what_is_secret_is_not_in_the_list_of_processes() {
        let curl = Fake::new(CURL_LIKE);
        let answer = send(&curl, "x", &request(Way::Put), &Stop::default()).unwrap();
        let lines: Vec<_> = answer.body.lines().collect();
        assert_eq!(lines[0], "args: --disable --config -");
        assert!(lines.contains(&r#"header = "Authorization: Bearer s3\"cr\\et""#));
        assert!(lines.contains(&r#"header = "Content-Type: image/png""#));
        assert!(lines.contains(&r#"url = "https://x/\"a\"\\b""#));
        assert_eq!(lines.last(), Some(&"file: PNG"));
        let file = lines
            .iter()
            .find_map(|line| line.strip_prefix("upload-file = "))
            .unwrap()
            .trim_matches('"');
        assert!(file.ends_with("/my shot.png"), "{file}");
        assert!(!Path::new(file).exists(), "it stays behind");
    }

    #[test]
    fn each_way_sends_the_file_as_it_should() {
        let told = |way| options(&request(way), Path::new("/run/x.png")).unwrap();
        let post = told(Way::Post);
        assert!(post.contains("\ndata-binary = \"@/run/x.png\"\n"), "{post}");
        let form = told(Way::Form("file".into()));
        assert!(
            form.contains("\nform = \"file=@\\\"/run/x.png\\\";type=image/png\"\n"),
            "{form}"
        );
        assert!(!form.contains("Content-Type"), "{form}");

        let mut request = request(Way::Post);
        request.headers[0].1 = "x\r\nHost: evil".into();
        assert!(options(&request, Path::new("/run/x.png")).is_err());
    }

    #[test]
    fn a_large_image_may_take_longer() {
        let most = |body: &[u8]| {
            let request = Request {
                body,
                ..request(Way::Put)
            };
            let told = options(&request, Path::new("/run/x.png")).unwrap();
            let mut lines = told.lines();
            let most = lines.find_map(|line| line.strip_prefix("max-time = "));
            most.unwrap().parse::<u64>().unwrap()
        };
        assert_eq!(most(b"PNG"), 300);
        assert_eq!(most(&vec![0; 3 << 20]), 300 + 314);
    }

    #[test]
    fn answers_are_read_whatever_is_in_them() {
        let answer = read_answer(b"line\nother \xff\n\n201\n\nhttps://x/y").unwrap();
        assert_eq!(answer.status, 201);
        assert_eq!(answer.body, "line\nother \u{fffd}");
        assert_eq!(answer.location, "https://x/y");
        assert_eq!(answer.redirect, "");
        assert_eq!(read_answer(b"\n204\n\n").unwrap().body, "");
        let old = read_answer(b"stored\n201\n\n%header{location}").unwrap();
        assert_eq!((old.body.as_str(), old.location.as_str()), ("stored", ""));
        assert!(read_answer(b"200").is_none());
        assert!(read_answer(b"").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn failures_are_told_in_plain_words() {
        let told = |script: &str| {
            let curl = Fake::new(&format!("cat >/dev/null; {script}"));
            send(&curl, "x.example", &request(Way::Put), &Stop::default()).unwrap_err()
        };
        assert_eq!(
            told("echo 'curl: (28) Operation too slow.' >&2; exit 28"),
            "x.example stopped answering"
        );
        assert_eq!(
            told("echo 'curl: (28) Operation timed out after 300 milliseconds' >&2; exit 28"),
            "it took longer than 5 minutes to send it to x.example"
        );
        assert_eq!(
            told("echo 'curl: (7) Failed to connect' >&2; exit 7"),
            "nothing answers at x.example"
        );
        assert_eq!(
            told("echo 'curl: (56) Connection reset by peer' >&2; exit 56"),
            "Connection reset by peer"
        );
        let missing = send(
            "veil-no-such-curl",
            "x.example",
            &request(Way::Put),
            &Stop::default(),
        );
        assert_eq!(
            missing.unwrap_err(),
            "curl is not installed: install it to upload captures"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_habits_of_the_person_do_not_change_what_comes_back() {
        if !crate::test_tools::has(&["curl"]) {
            return;
        }
        let home = std::env::temp_dir().join(format!("veil-curlrc-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".curlrc"), "include\noutput = /dev/null\nfail\n").unwrap();
        let curl = Fake::new(&format!("HOME='{}' exec curl \"$@\"", home.display()));
        let stop = Stop::default();
        let refused = "HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nbad token";
        let (host, heard) = serve(Some(refused), &stop);
        let request = Request {
            address: format!("http://{host}/up"),
            ..request(Way::Post)
        };
        let answer = send(&curl, &host, &request, &stop);
        std::fs::remove_dir_all(&home).unwrap();
        let answer = answer.unwrap();
        assert_eq!((answer.status, answer.body.as_str()), (403, "bad token"));
        heard.join().unwrap();
    }

    /// A server that hears one request and answers it with `answer`, or never, and then has it
    /// called off.
    fn serve(answer: Option<&'static str>, stop: &Stop) -> (String, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let stop = stop.clone();
        let heard = thread::spawn(move || {
            let (mut caller, _) = listener.accept().unwrap();
            let mut heard = Vec::new();
            let mut chunk = [0; 4096];
            // The request is over when it has the body, which is the same in every test.
            while !String::from_utf8_lossy(&heard).contains("PNG") {
                let read = caller.read(&mut chunk).unwrap();
                assert!(read > 0, "it hung up: {}", String::from_utf8_lossy(&heard));
                heard.extend(&chunk[..read]);
            }
            if let Some(answer) = answer {
                caller.write_all(answer.as_bytes()).unwrap();
            } else {
                stop.call_off();
                // Until curl is gone.
                let _ = caller.read_to_end(&mut Vec::new());
            }
            String::from_utf8_lossy(&heard).into_owned()
        });
        (host, heard)
    }

    fn sent(host: &str, path: &str, way: Way, stop: &Stop) -> Result<Answer, String> {
        let request = Request {
            address: format!("http://{host}/{path}"),
            headers: vec![("Authorization".into(), "Bearer s3cr3t".into())],
            ..request(way)
        };
        send("curl", host, &request, stop)
    }

    #[test]
    fn curl_does_what_it_is_told() {
        if !crate::test_tools::has(&["curl"]) {
            return;
        }
        let stop = Stop::default();
        let created =
            "HTTP/1.1 201 Created\r\nLocation: /i/x.png\r\nContent-Length: 6\r\n\r\nstored";
        let (host, heard) = serve(Some(created), &stop);
        // What a pattern of addresses would be.
        let answer = sent(&host, "a{b,c}[1-3].png?x=%20y", Way::Put, &stop).unwrap();
        assert_eq!((answer.status, answer.body.as_str()), (201, "stored"));
        assert_eq!(answer.location, "/i/x.png");
        let heard = heard.join().unwrap();
        assert!(
            heard.starts_with("PUT /a{b,c}[1-3].png?x=%20y HTTP/1.1\r\n"),
            "{heard}"
        );
        assert!(heard.contains("\r\nAuthorization: Bearer s3cr3t\r\n"));
        assert!(heard.contains("\r\nContent-Type: image/png\r\n"));
        assert!(heard.contains("\r\nContent-Length: 3\r\n"));

        let found = "HTTP/1.1 302 Found\r\nLocation: /login\r\nContent-Length: 0\r\n\r\n";
        let (host, heard) = serve(Some(found), &stop);
        let answer = sent(&host, "up", Way::Form("file".into()), &stop).unwrap();
        assert_eq!(answer.status, 302);
        assert_eq!(answer.redirect, format!("http://{host}/login"));
        let heard = heard.join().unwrap();
        assert!(heard.starts_with("POST /up "), "{heard}");
        assert!(
            heard.contains(r#"form-data; name="file"; filename="my shot.png""#),
            "{heard}"
        );

        let (host, heard) = serve(None, &stop);
        let began = Instant::now();
        assert!(sent(&host, "up", Way::Post, &stop).is_err());
        assert!(began.elapsed() < Duration::from_secs(10));
        // The server hears of it because no curl stays behind.
        assert!(heard.join().unwrap().starts_with("POST /up "));

        let nobody = sent("127.0.0.1:1", "up", Way::Post, &Stop::default());
        assert_eq!(nobody.unwrap_err(), "nothing answers at 127.0.0.1:1");
    }
}
