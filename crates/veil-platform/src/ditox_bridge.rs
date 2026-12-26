//! Talking to Ditox, which keeps the history of the clipboard.
//!
//! It takes JSON-RPC 2.0 over a socket, in frames of `Content-Length: <n>\r\n\r\n<body>`. It may
//! not be there, or be stuck, and neither is a reason for Veil to wait.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::{Value, json};

#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(windows)]
use uds_windows::UnixStream;

use crate::ocr::find_in_path;

pub const DITOX_GITHUB_URL: &str = "https://github.com/grok-insider/ditox";

/// As much as Ditox ever sends.
const LARGEST_ANSWER: usize = 256 << 20;

/// A picture in the history.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct DitoxImage {
    pub id: i64,
    #[serde(rename = "image_width")]
    pub width: Option<u32>,
    #[serde(rename = "image_height")]
    pub height: Option<u32>,
    pub source_app: Option<String>,
}

/// A conversation with a running Ditox, to be over by a set moment.
pub struct Ditox(BufReader<Timed>);

impl Ditox {
    /// `None` when it is not running. All that is asked of it has to fit in `limit`.
    pub fn connect(limit: Duration) -> Option<Self> {
        Self::connect_at(&socket_path()?, limit)
    }

    fn connect_at(path: &Path, limit: Duration) -> Option<Self> {
        let stream = UnixStream::connect(path).ok()?;
        let until = Instant::now() + limit;
        Some(Self(BufReader::new(Timed { stream, until })))
    }

    /// Add `text` to the history. What is in the clipboard stays there.
    pub fn add_text(&mut self, text: &str) -> Result<(), String> {
        let text = STANDARD.encode(text);
        self.ask("clipboard.ingest", json!({ "kind": "text", "data": text }))?;
        Ok(())
    }

    /// The last pictures that were copied, the newest first.
    pub fn images(&mut self, limit: u32) -> Result<Vec<DitoxImage>, String> {
        let wanted = json!({ "filter": "images", "limit": limit, "compact": true });
        let list = self.ask("entries.list", wanted)?;
        let entries = list["entries"].as_array().into_iter().flatten();
        Ok(entries
            .filter_map(|entry| DitoxImage::deserialize(entry).ok())
            .collect())
    }

    /// A small version of the picture `id`.
    pub fn thumbnail(&mut self, id: i64) -> Result<Vec<u8>, String> {
        self.picture("entries.get_thumb", id)
    }

    pub fn image(&mut self, id: i64) -> Result<Vec<u8>, String> {
        self.picture("entries.get_image", id)
    }

    fn picture(&mut self, method: &str, id: i64) -> Result<Vec<u8>, String> {
        let picture = self.ask(method, json!({ "id": id }))?;
        let data = picture["data"].as_str().unwrap_or_default();
        STANDARD
            .decode(data)
            .map_err(|err| format!("Ditox sent a picture that cannot be read: {err}"))
    }

    fn ask(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let question = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let answer = self.exchange(question.to_string().as_bytes());
        let answer = answer.map_err(|err| match err.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
                "Ditox does not answer".to_string()
            }
            _ => format!("the connection to Ditox broke: {err}"),
        })?;
        let mut answer: Value = serde_json::from_slice(&answer)
            .map_err(|err| format!("Ditox answered something else: {err}"))?;
        if let Some(error) = answer.get("error").filter(|error| !error.is_null()) {
            let why = error["message"].as_str().unwrap_or("it could not do it");
            return Err(format!("Ditox: {why}"));
        }
        let result = answer.get_mut("result").map(Value::take);
        result.ok_or_else(|| "Ditox answered something else".into())
    }

    fn exchange(&mut self, question: &[u8]) -> io::Result<Vec<u8>> {
        self.0.get_mut().write_all(&encode_frame(question))?;
        read_frame(&mut self.0)?.ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
    }
}

/// Whether there is a Ditox to talk to right now.
pub fn is_running() -> bool {
    Ditox::connect(Duration::ZERO).is_some()
}

pub fn is_installed() -> bool {
    ["ditoxd", "ditox"].into_iter().any(find_in_path) || is_running()
}

/// What is read and written until a set moment, however slowly the other side goes.
struct Timed {
    stream: UnixStream,
    until: Instant,
}

impl Timed {
    fn left(&self) -> io::Result<Option<Duration>> {
        match self.until.saturating_duration_since(Instant::now()) {
            Duration::ZERO => Err(io::ErrorKind::TimedOut.into()),
            left => Ok(Some(left)),
        }
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(self.left()?)?;
        self.stream.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(self.left()?)?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn socket_path() -> Option<PathBuf> {
    socket_path_from(|name| std::env::var_os(name).filter(|value| !value.is_empty()))
}

/// Where Ditox listens, which it finds out in the same way.
fn socket_path_from(env: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    if let Some(chosen) = env("DITOX_SOCKET") {
        return Some(chosen.into());
    }
    // A test with a clipboard of its own has nothing to do with the Ditox of whoever runs it.
    if env("VEIL_CLIPBOARD_MOCK").is_some() {
        return None;
    }
    let runtime =
        env("XDG_RUNTIME_DIR").or_else(|| env("LOCALAPPDATA").filter(|_| cfg!(windows)))?;
    Some(PathBuf::from(runtime).join("ditox").join("rpc.sock"))
}

pub fn encode_frame(body: &[u8]) -> Vec<u8> {
    let head = format!("Content-Length: {}\r\n\r\n", body.len());
    [head.as_bytes(), body].concat()
}

/// The body of the next frame, or `None` when the other side has closed the connection.
pub fn read_frame(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    const LONGEST_LINE: u64 = 4096;
    let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what);
    let mut length = None;
    loop {
        let mut line = Vec::new();
        let read = reader
            .by_ref()
            .take(LONGEST_LINE)
            .read_until(b'\n', &mut line)?;
        let line = String::from_utf8_lossy(&line).trim().to_ascii_lowercase();
        if read == 0 {
            return Ok(None);
        }
        if let Some(said) = line.strip_prefix("content-length:") {
            length = said.trim().parse::<usize>().ok();
        } else if line.is_empty() && length.is_some() {
            break;
        }
    }
    let length = length.filter(|length| *length <= LARGEST_ANSWER);
    let length = length.ok_or_else(|| invalid("it is too large"))?;
    let mut body = Vec::new();
    // Room is made as it comes, whatever was announced.
    reader.by_ref().take(length as u64).read_to_end(&mut body)?;
    if body.len() < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(body))
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread;

    use super::*;

    const LIMIT: Duration = Duration::from_secs(5);

    /// A socket where `serve` sees to whoever comes first.
    fn served(serve: impl FnOnce(UnixStream) + Send + 'static) -> PathBuf {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let number = MADE.fetch_add(1, Ordering::Relaxed);
        let name = format!("veil-ditox-{}-{number}.sock", std::process::id());
        let path = std::env::temp_dir().join(name);
        let listener = UnixListener::bind(&path).unwrap();
        thread::spawn({
            let path = path.clone();
            move || {
                let (stream, _) = listener.accept().unwrap();
                std::fs::remove_file(path).unwrap();
                serve(stream);
            }
        });
        path
    }

    /// Answers every question with what `answer` makes of it: its method and its params.
    fn answering(answer: impl Fn(&str, &Value) -> Value + Send + 'static) -> PathBuf {
        served(move |stream| {
            let mut reader = BufReader::new(stream);
            while let Ok(Some(question)) = read_frame(&mut reader) {
                let question: Value = serde_json::from_slice(&question).unwrap();
                assert_eq!(question["jsonrpc"], "2.0");
                let mut reply = answer(question["method"].as_str().unwrap(), &question["params"]);
                reply["id"] = question["id"].clone();
                let reply = encode_frame(reply.to_string().as_bytes());
                reader.get_mut().write_all(&reply).unwrap();
            }
        })
    }

    #[test]
    fn a_text_goes_the_way_ditox_takes_it() {
        let path = answering(|method, params| {
            assert_eq!(method, "clipboard.ingest");
            // It takes nothing it does not know.
            assert_eq!(*params, json!({ "kind": "text", "data": "SG9sYSDDsQ==" }));
            json!({ "result": { "stored": true, "id": 7, "reason": "" } })
        });
        let mut ditox = Ditox::connect_at(&path, LIMIT).unwrap();
        ditox.add_text("Hola ñ").unwrap();
        ditox.add_text("Hola ñ").unwrap();
    }

    #[test]
    fn pictures_are_listed_and_fetched() {
        let path = answering(|method, params| match method {
            "entries.list" => {
                assert_eq!(params["filter"], "images");
                json!({ "result": { "entries": [
                    { "id": 42, "mime": null, "image_width": 640, "image_height": 360,
                      "source_app": "firefox", "favorite": true },
                    { "id": "broken" },
                    { "id": 43 },
                ] } })
            }
            "entries.get_thumb" => json!({ "result": { "data": STANDARD.encode("small") } }),
            "entries.get_image" => {
                let whole = "x".repeat(300_000);
                json!({ "result": { "data": STANDARD.encode(whole) } })
            }
            other => panic!("{other}"),
        });
        let mut ditox = Ditox::connect_at(&path, LIMIT).unwrap();
        let images = ditox.images(20).unwrap();
        assert_eq!(images.len(), 2, "one bad entry costs only itself");
        assert_eq!((images[0].id, images[0].width), (42, Some(640)));
        assert_eq!(images[0].source_app.as_deref(), Some("firefox"));
        assert_eq!((images[1].id, images[1].height), (43, None));
        assert_eq!(ditox.thumbnail(42).unwrap(), b"small");
        assert_eq!(ditox.image(42).unwrap().len(), 300_000);
    }

    #[test]
    fn what_goes_wrong_is_told() {
        let path =
            answering(|_, _| json!({ "error": { "code": -32602, "message": "invalid id" } }));
        let mut ditox = Ditox::connect_at(&path, LIMIT).unwrap();
        assert_eq!(ditox.image(1).unwrap_err(), "Ditox: invalid id");

        for junk in [
            &b"Content-Length: 5\r\n\r\nhal"[..],
            b"Content-Length: 99999999999999999999\r\n\r\n",
            b"Content-Length: 999999999\r\n\r\n",
            b"Content-Length: -1\r\n\r\n",
            b"Content-Length: 4\n\njunk",
            b"Content-Length: 2\n\n[]",
            b"Content-Length: 4\n\ntrue",
            b"",
        ] {
            let path = served(move |mut stream| {
                let _ = stream.write_all(junk);
            });
            let mut ditox = Ditox::connect_at(&path, LIMIT).unwrap();
            assert!(ditox.image(1).is_err());
        }
    }

    #[test]
    fn all_of_it_has_one_limit() {
        for pause in [Duration::from_secs(60), Duration::from_millis(20)] {
            let path = served(move |mut stream| {
                let _ = stream.write_all(b"Content-Length: 5000\r\n\r\n");
                while stream.write_all(b"x").is_ok() {
                    thread::sleep(pause);
                }
            });
            let began = Instant::now();
            let mut ditox = Ditox::connect_at(&path, Duration::from_millis(200)).unwrap();
            assert_eq!(ditox.thumbnail(1).unwrap_err(), "Ditox does not answer");
            assert!(ditox.thumbnail(2).is_err());
            assert!(began.elapsed() < Duration::from_secs(3), "{pause:?}");
        }
    }

    #[test]
    fn a_socket_nobody_listens_at_is_no_ditox() {
        let path = std::env::temp_dir().join(format!("veil-ditox-stale-{}", std::process::id()));
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        assert!(Ditox::connect_at(&path, LIMIT).is_none());
        std::fs::remove_file(&path).unwrap();
        assert!(Ditox::connect_at(&path, LIMIT).is_none());
    }

    #[test]
    fn the_socket_is_where_ditox_puts_it() {
        let of = |set: &[(&str, &str)]| {
            let found = socket_path_from(|name| {
                let (_, value) = set.iter().find(|(own, _)| *own == name)?;
                Some(value.into())
            });
            found.map(|path| path.to_string_lossy().into_owned())
        };
        let runtime = ("XDG_RUNTIME_DIR", "/run/user/1000");
        let mocked = ("VEIL_CLIPBOARD_MOCK", "/tmp/mock");
        let chosen = ("DITOX_SOCKET", "/x/ditox.sock");
        assert_eq!(of(&[]), None);
        assert_eq!(of(&[runtime]).unwrap(), "/run/user/1000/ditox/rpc.sock");
        assert_eq!(of(&[runtime, chosen]).unwrap(), "/x/ditox.sock");
        assert_eq!(of(&[runtime, mocked]), None);
        assert_eq!(of(&[mocked, chosen]).unwrap(), "/x/ditox.sock");
    }
}
