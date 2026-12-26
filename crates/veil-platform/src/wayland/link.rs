//! A connection to the compositor that never waits for longer than it is told to.

use std::env;
use std::io::ErrorKind;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use wayland_client::backend::WaylandError;
use wayland_client::{Connection, DispatchError, EventQueue, QueueHandle};

use super::in_use::Feeler;
use super::state::State;
use crate::PlatformError;

/// Answers take well under a millisecond when all is well.
const ANSWER_LIMIT: Duration = Duration::from_secs(2);
/// A compositor that is just starting, or starting anew, is not there for a moment.
const CONNECT_LIMIT: Duration = Duration::from_millis(200);
/// Some only say where a surface is once they have drawn it.
const FEELER_LIMIT: Duration = Duration::from_millis(100);

pub struct Link {
    connection: Connection,
    queue: EventQueue<State>,
    pub state: State,
}

impl Link {
    /// Connect and find out about the screens, and which of them is in use if nobody has told yet.
    pub fn open(ask_in_use: bool) -> Result<Self, PlatformError> {
        let connection = connect()?;
        let queue = connection.new_event_queue();
        connection.display().get_registry(&queue.handle(), ());
        let mut link = Self {
            connection,
            queue,
            state: State::default(),
        };
        link.roundtrip()?;
        if link.state.outputs.is_empty() {
            return Err(PlatformError::NoOutputs);
        }
        link.state.ask_more(&link.queue.handle());
        link.roundtrip()?;
        if ask_in_use && link.state.outputs.len() > 1 {
            link.state.feeler = Feeler::new(&link.state, &link.queue.handle());
            if link.state.feeler.is_some() {
                link.wait(Instant::now() + FEELER_LIMIT, |state| {
                    state.in_use.is_some()
                })?;
                link.state.feeler = None;
            }
        }
        Ok(link)
    }

    pub fn handle(&self) -> QueueHandle<State> {
        self.queue.handle()
    }

    /// Have what was asked on its way now. Whoever reads or waits next finds out if it cannot be.
    pub fn send(&self) {
        let _ = self.connection.flush();
    }

    /// Wait until the compositor has seen to everything asked of it.
    fn roundtrip(&mut self) -> Result<(), PlatformError> {
        let answered = self.state.answered + 1;
        self.connection.display().sync(&self.queue.handle(), ());
        if self.wait(Instant::now() + ANSWER_LIMIT, |state| {
            state.answered >= answered
        })? {
            return Ok(());
        }
        Err(PlatformError::WaylandConnect(
            "the compositor does not answer".into(),
        ))
    }

    /// Follow what the compositor says until `done` has heard enough. `false` when that has not
    /// happened by `until`.
    pub fn wait(
        &mut self,
        until: Instant,
        done: impl Fn(&State) -> bool,
    ) -> Result<bool, PlatformError> {
        loop {
            self.queue.dispatch_pending(&mut self.state).map_err(lost)?;
            if done(&self.state) {
                // What was asked meanwhile is on its way before anybody goes and does something else.
                self.send();
                return Ok(true);
            }
            let all_sent = match self.connection.flush() {
                Ok(()) => true,
                Err(WaylandError::Io(err)) if err.kind() == ErrorKind::WouldBlock => false,
                Err(err) => return Err(lost(err)),
            };
            let Some(reading) = self.queue.prepare_read() else {
                continue;
            };
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            let events = if all_sent {
                PollFlags::IN
            } else {
                PollFlags::IN | PollFlags::OUT
            };
            let limit = Timespec::try_from(left).ok();
            let ready = poll(
                &mut [PollFd::from_borrowed_fd(reading.connection_fd(), events)],
                limit.as_ref(),
            );
            match ready {
                Ok(0) | Err(rustix::io::Errno::INTR) => continue,
                Ok(_) => {}
                Err(err) => return Err(lost(err)),
            }
            match reading.read() {
                Err(WaylandError::Io(err)) if err.kind() == ErrorKind::WouldBlock => {}
                read => drop(read.map_err(lost)?),
            }
        }
    }
}

/// The connection is of no use any more.
fn lost(err: impl Into<Lost>) -> PlatformError {
    PlatformError::WaylandDispatch(err.into().0)
}

struct Lost(String);

macro_rules! lost_from {
    ($($error:ty),*) => {
        $(impl From<$error> for Lost {
            fn from(err: $error) -> Self {
                Self(err.to_string())
            }
        })*
    };
}

lost_from!(DispatchError, WaylandError, rustix::io::Errno);

fn connect() -> Result<Connection, PlatformError> {
    let failed = |reason: String| PlatformError::WaylandConnect(reason);
    // A connection that whoever started Veil had ready for it.
    if env::var_os("WAYLAND_SOCKET").is_some() {
        return Connection::connect_to_env().map_err(|err| failed(err.to_string()));
    }
    let name = env::var_os("WAYLAND_DISPLAY").filter(|name| !name.is_empty());
    let name = PathBuf::from(name.ok_or_else(|| failed("WAYLAND_DISPLAY is not set".into()))?);
    let path = if name.is_absolute() {
        name
    } else {
        let runtime = env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty());
        PathBuf::from(runtime.ok_or_else(|| failed("XDG_RUNTIME_DIR is not set".into()))?)
            .join(name)
    };
    let until = Instant::now() + CONNECT_LIMIT;
    loop {
        match UnixStream::connect(&path) {
            Ok(stream) => {
                return Connection::from_socket(stream).map_err(|err| failed(err.to_string()));
            }
            Err(err) if may_pass(err.kind()) && Instant::now() < until => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(err) => return Err(failed(format!("{}: {err}", path.display()))),
        }
    }
}

fn may_pass(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::NotFound | ErrorKind::ConnectionRefused | ErrorKind::WouldBlock
    )
}
