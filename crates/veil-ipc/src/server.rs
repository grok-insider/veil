//! The daemon's side: hold the one place there is, and answer every client on a thread of its
//! own, so one that is slow or silent keeps nobody else waiting.

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use crate::messages::{Request, Response};
use crate::{IpcError, transport, write_line};

/// How long a client has to say what it wants, and to take the answer.
const CLIENT_PATIENCE: Duration = Duration::from_secs(2);
/// Clients answered at once. More than this is something gone wrong on their side.
const MAX_CLIENTS: usize = 32;

pub struct Server {
    listener: transport::Listener,
    path: PathBuf,
    lock: File,
}

impl Server {
    /// Take the daemon's place at `path`, which one process holds at a time.
    pub fn bind(path: &Path) -> Result<Self, IpcError> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            transport::create_private_folder(parent)?;
        }
        let lock = open_beside(path, LOCK)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(IpcError::AlreadyRunning(path.to_path_buf()));
            }
            Err(TryLockError::Error(err)) => return Err(err.into()),
        }
        // Versions before the lock existed can still be holding the place. On Windows an answer
        // would prove nothing: the port that is written there can be anybody's by now.
        #[cfg(unix)]
        if transport::connect(path, Duration::from_millis(150)).is_ok() {
            return Err(IpcError::AlreadyRunning(path.to_path_buf()));
        }
        match fs::remove_file(path) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err.into()),
            _ => {}
        }
        let listener = transport::Listener::bind(path)?;
        Ok(Self {
            listener,
            path: path.to_path_buf(),
            lock,
        })
    }

    /// Answer clients from now on, each on its own thread.
    pub fn start(
        self,
        answer: impl Fn(Request) -> Response + Send + Sync + 'static,
    ) -> io::Result<Running> {
        let clients = Arc::new(Clients::default());
        let stopping = Arc::new(AtomicBool::new(false));
        let running = Running {
            path: self.path,
            clients: Arc::clone(&clients),
            stopping: Arc::clone(&stopping),
            _lock: self.lock,
        };
        let listener = self.listener;
        let answer = Arc::new(answer);
        thread::Builder::new()
            .name("veil-ipc".into())
            .spawn(move || {
                while !stopping.load(Ordering::SeqCst) {
                    let stream = match listener.accept() {
                        Ok(stream) => stream,
                        Err(_) => {
                            // Out of file descriptors, or the client left already: neither is a
                            // reason to stop listening.
                            thread::sleep(Duration::from_millis(50));
                            continue;
                        }
                    };
                    let Some(place) = Clients::enter(&clients) else {
                        continue;
                    };
                    let answer = Arc::clone(&answer);
                    // When there is no thread to be had the client sees the connection close.
                    let _ = thread::Builder::new()
                        .name("veil-client".into())
                        .spawn(move || {
                            let _ = serve(stream, answer.as_ref());
                            drop(place);
                        });
                }
            })?;
        Ok(running)
    }
}

/// Its lock belongs to the daemon, and goes free with the process however that ends.
const LOCK: &str = ".lock";

fn beside(path: &Path, extension: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(extension);
    name.into()
}

/// A file to be locked, with the name of the place at `path` and `extension` after it.
pub fn open_beside(path: &Path, extension: &str) -> io::Result<File> {
    File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(beside(path, extension))
}

/// Hold a place that is no daemon's, for as long as what this returns is kept: whoever writes there
/// finds out with [`is_held`] whether somebody still waits for it.
pub fn hold(path: &Path) -> io::Result<File> {
    let lock = open_beside(path, LOCK)?;
    lock.try_lock()?;
    Ok(lock)
}

/// Whether somebody holds the place at `path`. That of the daemon is, be it one that is ending.
pub fn is_held(path: &Path) -> bool {
    File::open(beside(path, LOCK))
        .is_ok_and(|lock| matches!(lock.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

fn serve(
    mut stream: transport::Stream,
    answer: &dyn Fn(Request) -> Response,
) -> Result<(), IpcError> {
    stream.set_patience(CLIENT_PATIENCE)?;
    let Some(line) = stream.read_request()? else {
        return Ok(());
    };
    let response = match serde_json::from_str(&line) {
        Ok(request) => answer(request),
        Err(err) => Response::Error {
            message: format!("invalid request: {err}"),
        },
    };
    Ok(write_line(&mut stream, &response)?)
}

/// A server that is answering. The place stays taken until this is dropped.
pub struct Running {
    path: PathBuf,
    clients: Arc<Clients>,
    stopping: Arc<AtomicBool>,
    _lock: File,
}

impl Running {
    /// Let the answers under way reach their clients, then leave the place free.
    pub fn stop(self) {
        self.stopping.store(true, Ordering::SeqCst);
        // Wakes the listener, which finds it has to stop.
        let _ = transport::connect(&self.path, Duration::from_millis(100));
        let _ = fs::remove_file(&self.path);
        self.clients.wait_until_none(CLIENT_PATIENCE);
    }
}

#[derive(Default)]
struct Clients {
    count: Mutex<usize>,
    left: Condvar,
}

struct Place(Arc<Clients>);

impl Clients {
    fn enter(this: &Arc<Self>) -> Option<Place> {
        let mut count = this.count.lock().unwrap_or_else(PoisonError::into_inner);
        if *count >= MAX_CLIENTS {
            return None;
        }
        *count += 1;
        Some(Place(Arc::clone(this)))
    }

    fn wait_until_none(&self, limit: Duration) {
        let count = self.count.lock().unwrap_or_else(PoisonError::into_inner);
        drop(
            self.left
                .wait_timeout_while(count, limit, |count| *count > 0),
        );
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        *self.0.count.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        self.0.left.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::sync::mpsc;
    use std::time::Instant;

    use super::*;
    use crate::send;

    const PATIENCE: Duration = Duration::from_secs(5);

    /// Where a test's own daemon listens.
    fn place(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("veil-ipc-{}-{name}", std::process::id()))
            .join("ipc.sock")
    }

    fn pong(path: &Path) -> Running {
        Server::bind(path)
            .unwrap()
            .start(|_| Response::Pong)
            .unwrap()
    }

    fn leave(path: &Path, running: Running) {
        running.stop();
        let folder = path.parent().unwrap();
        fs::remove_file(folder.join("ipc.sock.lock")).unwrap();
        fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn requests_arrive_and_answers_come_back() {
        let path = place("round");
        assert!(matches!(
            send(&path, &Request::Ping, PATIENCE),
            Err(IpcError::NotRunning)
        ));
        let running = Server::bind(&path)
            .unwrap()
            .start(|request| match request {
                Request::Pin { path } => Response::Error {
                    message: path.display().to_string(),
                },
                _ => Response::Accepted,
            })
            .unwrap();
        assert_eq!(
            send(&path, &Request::Ping, PATIENCE).unwrap(),
            Response::Accepted
        );
        let odd = "/tmp/a \"quoted\"\nñame.png";
        let echoed = send(&path, &Request::Pin { path: odd.into() }, PATIENCE).unwrap();
        assert_eq!(
            echoed,
            Response::Error {
                message: odd.into()
            }
        );
        leave(&path, running);
        assert!(matches!(
            send(&path, &Request::Ping, PATIENCE),
            Err(IpcError::NotRunning)
        ));
    }

    #[test]
    fn a_place_is_held_for_as_long_as_somebody_waits_there() {
        let folder = place("held").parent().unwrap().to_path_buf();
        fs::create_dir(&folder).unwrap();
        let place = folder.join("picture.png");
        assert!(!is_held(&place));
        let held = hold(&place).unwrap();
        assert!(is_held(&place) && hold(&place).is_err());
        drop(held);
        assert!(!is_held(&place));
        fs::remove_dir_all(&folder).unwrap();
        assert!(!is_held(&place));
    }

    #[test]
    fn a_silent_client_keeps_nobody_waiting() {
        let path = place("silent");
        let running = pong(&path);
        let silent: Vec<_> = (0..8)
            .map(|_| transport::connect(&path, PATIENCE).unwrap())
            .collect();
        let asked = Instant::now();
        assert_eq!(
            send(&path, &Request::Ping, PATIENCE).unwrap(),
            Response::Pong
        );
        assert!(
            asked.elapsed() < CLIENT_PATIENCE,
            "waited {:?}",
            asked.elapsed()
        );
        drop(silent);
        leave(&path, running);
    }

    #[test]
    fn a_daemon_that_does_not_answer_is_not_mistaken_for_none() {
        let path = place("stuck");
        let (release, stuck) = mpsc::channel::<()>();
        let stuck = Mutex::new(stuck);
        let running = Server::bind(&path)
            .unwrap()
            .start(move |_| {
                let _ = stuck.lock().unwrap().recv();
                Response::Pong
            })
            .unwrap();
        let answer = send(&path, &Request::Ping, Duration::from_millis(50));
        assert!(matches!(answer, Err(IpcError::NoAnswer)), "{answer:?}");
        drop(release);
        leave(&path, running);
    }

    #[test]
    fn nonsense_gets_an_error_and_the_daemon_carries_on() {
        let path = place("nonsense");
        let running = pong(&path);
        for nonsense in [
            &b"hello\n"[..],
            b"{}\n",
            b"\xff\xfe\n",
            b"\n",
            b"",
            &[b'x'; 200_000],
        ] {
            let mut client = transport::connect(&path, PATIENCE).unwrap();
            let _ = client.write_all(nonsense);
            client.finish_sending();
            let mut answer = Vec::new();
            let _ = client.read_to_end(&mut answer);
            assert!(
                answer.is_empty() || answer.starts_with(b"{\"status\":\"error\""),
                "{answer:?}"
            );
        }
        assert_eq!(
            send(&path, &Request::Ping, PATIENCE).unwrap(),
            Response::Pong
        );
        leave(&path, running);
    }

    #[test]
    fn only_one_daemon_holds_the_place() {
        let path = place("single");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"left behind by a crash").unwrap();
        let running = pong(&path);
        assert!(is_held(&path));
        assert!(matches!(
            Server::bind(&path),
            Err(IpcError::AlreadyRunning(_))
        ));
        assert_eq!(
            send(&path, &Request::Ping, PATIENCE).unwrap(),
            Response::Pong
        );
        running.stop();
        assert!(!is_held(&path));
        leave(&path, pong(&path));
    }

    /// A daemon that is killed leaves its address, and its port goes to whoever wants it.
    #[cfg(windows)]
    #[test]
    fn what_a_killed_daemon_left_behind_leads_nobody_astray() {
        use std::net::{Ipv4Addr, TcpListener};

        let path = place("killed");
        leave(&path, pong(&path));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let stranger = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        stranger.set_nonblocking(true).unwrap();
        let port = stranger.local_addr().unwrap().port();
        transport::Address::of_this_process(port)
            .write(&path)
            .unwrap();

        let asked = Instant::now();
        let answer = send(&path, &Request::Ping, PATIENCE);
        assert!(matches!(answer, Err(IpcError::NotRunning)), "{answer:?}");
        let running = pong(&path);
        let nobody = stranger.accept().map(|(client, _)| client);
        assert!(
            nobody
                .as_ref()
                .is_err_and(|err| err.kind() == io::ErrorKind::WouldBlock),
            "somebody spoke to the stranger: {nobody:?}"
        );
        let took = asked.elapsed();
        assert!(took < Duration::from_millis(500), "took {took:?}");
        leave(&path, running);

        // Nobody has the port: Windows itself would try it for two seconds.
        drop(stranger);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        transport::Address::of_this_process(port)
            .write(&path)
            .unwrap();
        let asked = Instant::now();
        let answer = send(&path, &Request::Ping, PATIENCE);
        assert!(matches!(answer, Err(IpcError::NotRunning)), "{answer:?}");
        let took = asked.elapsed();
        assert!(took < Duration::from_millis(100), "took {took:?}");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn stopping_lets_the_last_answer_arrive() {
        let path = place("last");
        let (asked, was_asked) = mpsc::channel();
        let running = Server::bind(&path)
            .unwrap()
            .start(move |_| {
                asked.send(()).unwrap();
                thread::sleep(Duration::from_millis(100));
                Response::Accepted
            })
            .unwrap();
        let client = thread::spawn({
            let path = path.clone();
            move || send(&path, &Request::Shutdown, PATIENCE)
        });
        was_asked.recv().unwrap();
        leave(&path, running);
        assert_eq!(client.join().unwrap().unwrap(), Response::Accepted);
    }
}
