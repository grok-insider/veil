//! Questions to a compositor over its own socket, with a limit on how long and how much it may
//! answer.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::net::sockopt::{Timeout, set_socket_timeout, socket_peercred};
use rustix::net::{self, AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::PlatformError;

/// A reply takes well under a millisecond when all is well.
pub const LIMIT: Duration = Duration::from_millis(300);
const MOST_BYTES: usize = 4 * 1024 * 1024;

/// Send `question` to the socket at `path` and return the answer: all there is until the other
/// side closes, or until `complete` has seen enough.
pub fn ask(
    path: &Path,
    question: &[u8],
    limit: Duration,
    complete: impl Fn(&[u8]) -> bool,
) -> io::Result<Vec<u8>> {
    let until = Instant::now() + limit;
    let left = || match until.saturating_duration_since(Instant::now()) {
        Duration::ZERO => Err(io::Error::from(io::ErrorKind::TimedOut)),
        left => Ok(Some(left)),
    };
    let mut stream = connect(path, limit)?;
    stream.set_write_timeout(left()?)?;
    stream.write_all(question)?;
    let mut answer = Vec::new();
    let mut chunk = [0; 16 * 1024];
    while !complete(&answer) {
        stream.set_read_timeout(left()?)?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => answer.extend_from_slice(&chunk[..read]),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Err(err) => return Err(err),
        }
        if answer.len() > MOST_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the answer never ends",
            ));
        }
    }
    Ok(answer)
}

/// A connection to the socket at `path`. With as many waiting there as it takes, the next one would
/// be held up without end.
fn connect(path: &Path, limit: Duration) -> io::Result<UnixStream> {
    let flags = SocketFlags::CLOEXEC;
    let socket = net::socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None)?;
    set_socket_timeout(&socket, Timeout::Send, Some(limit))?;
    match net::connect(&socket, &SocketAddrUnix::new(path)?) {
        Ok(()) => Ok(socket.into()),
        Err(Errno::AGAIN) => Err(io::ErrorKind::TimedOut.into()),
        Err(err) => Err(err.into()),
    }
}

/// The configuration that whoever is behind the socket at `path` was told to read when it was
/// started. Hyprland and Niri do not say which one they have read.
pub fn config_of(path: &Path) -> Option<PathBuf> {
    let compositor = socket_peercred(connect(path, LIMIT).ok()?).ok()?.pid;
    let process = Path::new("/proc").join(compositor.as_raw_pid().to_string());
    let words = fs::read(process.join("cmdline")).ok()?;
    // It can be told from the folder where the compositor was started.
    let folder = fs::read_link(process.join("cwd")).unwrap_or_default();
    let config = folder.join(config_in(&words)?);
    config.is_absolute().then_some(config)
}

/// The configuration in the `words` that a compositor was started with. Each ends in a zero.
fn config_in(words: &[u8]) -> Option<&OsStr> {
    // Behind a `--` is a program for Niri to start.
    let mut words = words
        .split(|byte| *byte == 0)
        .take_while(|word| *word != b"--");
    let config = loop {
        let word = words.next()?;
        if [&b"-c"[..], b"--config"].contains(&word) {
            break words.next()?;
        }
        if let Some(config) = word.strip_prefix(b"--config=") {
            break config;
        }
    };
    Some(OsStr::from_bytes(config))
}

/// Whether the compositor called `name` goes by its configuration, once it was to read that again
/// and has `told` what is wrong with it. `Ok(false)` when it is gone.
pub fn reloaded(
    name: &'static str,
    told: io::Result<Option<String>>,
) -> Result<bool, PlatformError> {
    match told {
        Ok(None) => Ok(true),
        Ok(Some(problem)) => Err(PlatformError::ConfigRefused(problem)),
        // It has left its socket behind.
        Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => Ok(false),
        Err(_) => Err(PlatformError::NoAnswer(name)),
    }
}

/// What an answer in JSON says. The titles in it are as the programs wrote them, and those are not
/// always text in Unicode.
pub fn read<T: DeserializeOwned>(answer: &[u8]) -> Option<T> {
    serde_json::from_str(&String::from_utf8_lossy(answer)).ok()
}

/// `elements` without the ones told in a way that is not known here.
pub fn known<T: DeserializeOwned>(elements: Vec<Value>) -> Vec<T> {
    elements
        .into_iter()
        .filter_map(|element| serde_json::from_value(element).ok())
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread;

    use super::*;

    /// A socket where `answer` sees to the first question, which has to be `question`.
    pub(crate) fn served(
        question: &'static [u8],
        answer: impl FnOnce(UnixStream) + Send + 'static,
    ) -> PathBuf {
        let (path, listener) = bound();
        thread::spawn({
            let path = path.clone();
            move || {
                let caller = asked(&listener, question);
                let _ = std::fs::remove_file(path);
                answer(caller);
            }
        });
        path
    }

    /// A socket that is asked each of these questions in turn, and answers it after that long.
    pub(crate) fn served_in_turn(turns: Vec<(&'static [u8], Duration, Vec<u8>)>) -> PathBuf {
        let (path, listener) = bound();
        thread::spawn({
            let path = path.clone();
            move || {
                let last = turns.len() - 1;
                for (turn, (question, after, answer)) in turns.into_iter().enumerate() {
                    let mut caller = asked(&listener, question);
                    if turn == last {
                        let _ = std::fs::remove_file(&path);
                    }
                    thread::sleep(after);
                    let _ = caller.write_all(&answer);
                }
            }
        });
        path
    }

    fn bound() -> (PathBuf, UnixListener) {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "veil-ask-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        (path, listener)
    }

    /// Whoever comes next, who has to ask `question`.
    fn asked(listener: &UnixListener, question: &[u8]) -> UnixStream {
        let mut caller = listener.accept().unwrap().0;
        let mut asked = vec![0; question.len()];
        caller.read_exact(&mut asked).unwrap();
        assert_eq!(asked, question);
        caller
    }

    #[test]
    fn a_slow_or_endless_answer_is_given_up_on() {
        let began = Instant::now();
        let drips = served(b"?", |mut caller| {
            while caller.write_all(b"[").is_ok() {
                thread::sleep(Duration::from_millis(20));
            }
        });
        let err = ask(&drips, b"?", Duration::from_millis(200), |_| false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);

        let silent = served(b"?", |_caller| thread::sleep(Duration::from_secs(3)));
        let err = ask(&silent, b"?", Duration::from_millis(200), |_| false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(began.elapsed() < Duration::from_secs(2));

        let floods = served(
            b"?",
            |mut caller| while caller.write_all(&[b'['; 65536]).is_ok() {},
        );
        let err = ask(&floods, b"?", Duration::from_secs(20), |_| false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn one_that_lets_nobody_in_is_given_up_on_too() {
        let (path, listener) = bound();
        rustix::net::listen(&listener, 0).unwrap();
        let _waiting = UnixStream::connect(&path).unwrap();
        // Whoever is not gone by then finds nobody there any more.
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(3));
            drop(listener);
        });
        let err = ask(&path, b"?", Duration::from_millis(100), |_| false).unwrap_err();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn a_compositor_that_is_gone_is_told_from_one_that_does_not_answer() {
        let (path, listener) = bound();
        let reload = || {
            let answer = ask(&path, b"?", Duration::from_millis(100), |_| false);
            reloaded("Sway", answer.map(|_| None))
        };
        assert!(matches!(reload(), Err(PlatformError::NoAnswer("Sway"))));
        drop(listener);
        assert!(path.exists() && matches!(reload(), Ok(false)));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_compositor_is_started_with_its_configuration_in_many_ways() {
        let started = |words: &str| {
            let words = words.replace(' ', "\0") + "\0";
            config_in(words.as_bytes()).map(|config| config.to_str().unwrap().to_owned())
        };
        for with in [
            "niri -c /x/a",
            "niri --session --config=/x/a",
            "niri --config /x/a -- sh -c b",
            "Hyprland --watchdog-fd 4 --config /x/a",
        ] {
            assert_eq!(started(with).as_deref(), Some("/x/a"), "{with}");
        }
        for without in ["Hyprland", "niri --session -- sh -c b"] {
            assert_eq!(started(without), None, "{without}");
        }
    }

    #[test]
    fn an_answer_ends_with_the_connection_or_when_it_is_complete() {
        let closes = served(b"?", |mut caller| caller.write_all(b"done").unwrap());
        assert_eq!(ask(&closes, b"?", LIMIT * 10, |_| false).unwrap(), b"done");

        let stays = served(b"?", |mut caller| {
            caller.write_all(b"line\n").unwrap();
            thread::sleep(Duration::from_secs(3));
        });
        let answer = ask(&stays, b"?", LIMIT * 5, |answer| answer.ends_with(b"\n")).unwrap();
        assert_eq!(answer, b"line\n");
    }
}
