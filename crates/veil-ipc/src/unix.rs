//! A Unix socket only its owner can use.

use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::{IpcError, read_line};

pub fn socket_path() -> PathBuf {
    let set = |name| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(path) = set("VEIL_SOCKET") {
        return path;
    }
    let runtime = set("XDG_RUNTIME_DIR").or_else(|| {
        let usual = PathBuf::from(format!("/run/user/{}", own_uid()?));
        usual.is_dir().then_some(usual)
    });
    let folder = match runtime {
        Some(runtime) => runtime.join("veil"),
        None => std::env::temp_dir().join(format!("veil-{}", own_uid().unwrap_or_default())),
    };
    folder.join("ipc.sock")
}

fn own_uid() -> Option<u32> {
    Some(fs::metadata("/proc/self").ok()?.uid())
}

/// Create the folder of the socket for its owner alone, or refuse one that is somebody else's.
pub fn create_private_folder(folder: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let owner = fs::metadata(folder)?.uid();
    if owner != 0 && own_uid().is_some_and(|uid| uid != owner) {
        let message = format!("{} belongs to another user", folder.display());
        return Err(io::Error::new(ErrorKind::PermissionDenied, message));
    }
    Ok(())
}

pub fn connect(path: &Path, patience: Duration) -> Result<Stream, IpcError> {
    let stream = match UnixStream::connect(path) {
        Ok(stream) => Stream(stream),
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(IpcError::NotRunning);
        }
        Err(err) => return Err(err.into()),
    };
    stream.set_patience(patience)?;
    Ok(stream)
}

pub struct Listener(UnixListener);

impl Listener {
    pub fn bind(path: &Path) -> io::Result<Self> {
        let listener = UnixListener::bind(path)?;
        fs::set_permissions(path, Permissions::from_mode(0o600))?;
        Ok(Self(listener))
    }

    pub fn accept(&self) -> io::Result<Stream> {
        Ok(Stream(self.0.accept()?.0))
    }
}

pub struct Stream(UnixStream);

impl Stream {
    pub fn set_patience(&self, patience: Duration) -> io::Result<()> {
        self.0.set_read_timeout(Some(patience))?;
        self.0.set_write_timeout(Some(patience))
    }

    pub fn read_request(&mut self) -> io::Result<Option<String>> {
        read_line(&mut self.0)
    }

    #[cfg(test)]
    pub fn finish_sending(&self) {
        let _ = self.0.shutdown(std::net::Shutdown::Write);
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
