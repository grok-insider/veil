//! A loopback port. Any program on the machine can reach it, so each client first shows the token
//! written next to the port number, in a folder only this user can read.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use crate::{IpcError, MAX_LINE_BYTES, server};

pub fn socket_path() -> PathBuf {
    let set = |name| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(path) = set("VEIL_SOCKET") {
        return path;
    }
    set("LOCALAPPDATA")
        .unwrap_or_else(std::env::temp_dir)
        .join("veil")
        .join("ipc.addr")
}

pub fn create_private_folder(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(folder)
}

pub fn connect(path: &Path, patience: Duration) -> Result<Stream, IpcError> {
    // A daemon that was killed leaves its address behind, and the port may be another program's
    // by now: that one must not get the token. If it is nobody's, Windows tries it for seconds.
    if !server::is_held(path) {
        return Err(IpcError::NotRunning);
    }
    let Address { port, pid, token } = Address::read(path).ok_or(IpcError::NotRunning)?;
    let_in_front(pid);
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let inner = TcpStream::connect_timeout(&address, patience).map_err(|_| IpcError::NotRunning)?;
    let mut stream = Stream { inner, token };
    stream.set_patience(patience)?;
    let greeting = format!("{}\n", stream.token);
    stream.write_all(greeting.as_bytes())?;
    Ok(stream)
}

/// Let the daemon take the keyboard for the window it is asked for. Windows gives that right to
/// the program the person has just started, which can pass it on.
#[allow(unsafe_code)]
fn let_in_front(pid: u32) {
    // SAFETY: it takes a number, and refuses one that is no process.
    unsafe { AllowSetForegroundWindow(pid) };
}

/// What the address file says: where the daemon listens, which process it is and what to show it.
#[derive(Serialize, Deserialize)]
pub struct Address {
    port: u16,
    pid: u32,
    token: String,
}

impl Address {
    pub fn of_this_process(port: u16) -> Self {
        Self {
            port,
            pid: std::process::id(),
            token: new_token(),
        }
    }

    pub fn write(&self, path: &Path) -> io::Result<()> {
        fs::write(path, serde_json::to_vec(self)?)
    }

    fn read(path: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }
}

pub struct Listener {
    inner: TcpListener,
    token: String,
}

impl Listener {
    pub fn bind(path: &Path) -> io::Result<Self> {
        let inner = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = Address::of_this_process(inner.local_addr()?.port());
        address.write(path)?;
        Ok(Self {
            inner,
            token: address.token,
        })
    }

    pub fn accept(&self) -> io::Result<Stream> {
        let (inner, _) = self.inner.accept()?;
        Ok(Stream {
            inner,
            token: self.token.clone(),
        })
    }
}

pub struct Stream {
    inner: TcpStream,
    token: String,
}

impl Stream {
    pub fn set_patience(&self, patience: Duration) -> io::Result<()> {
        self.inner.set_nodelay(true)?;
        self.inner.set_read_timeout(Some(patience))?;
        self.inner.set_write_timeout(Some(patience))
    }

    /// The request, or `None` when the client left or does not know the token.
    pub fn read_request(&mut self) -> io::Result<Option<String>> {
        let mut lines = BufReader::new((&mut self.inner).take(MAX_LINE_BYTES)).lines();
        match lines.next().transpose()? {
            Some(token) if is_same(token.trim_end().as_bytes(), self.token.as_bytes()) => {
                lines.next().transpose()
            }
            _ => Ok(None),
        }
    }

    #[cfg(test)]
    pub fn finish_sending(&self) {
        let _ = self.inner.shutdown(std::net::Shutdown::Write);
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Compare without giving away, by how long it takes, how much of a guess was right.
fn is_same(guess: &[u8], token: &[u8]) -> bool {
    guess.len() == token.len()
        && guess
            .iter()
            .zip(token)
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0
}

/// 128 bits nobody can guess: the keys of `RandomState` come from the system's random source.
fn new_token() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let half = || {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u128(now);
        hasher.write_u32(std::process::id());
        hasher.finish()
    };
    format!("{:016x}{:016x}", half(), half())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_says_which_process_listens() {
        let path = std::env::temp_dir().join(format!("veil-ipc-{}.addr", std::process::id()));
        let listener = Listener::bind(&path).unwrap();
        let written = Address::read(&path).unwrap();
        assert_eq!(written.pid, std::process::id());
        assert_eq!(written.port, listener.inner.local_addr().unwrap().port());
        assert!(is_same(written.token.as_bytes(), listener.token.as_bytes()));
        // A client can come while it is being written.
        let whole = fs::read(&path).unwrap();
        fs::write(&path, &whole[..whole.len() - 1]).unwrap();
        assert!(Address::read(&path).is_none());
        fs::remove_file(&path).unwrap();
    }
}
