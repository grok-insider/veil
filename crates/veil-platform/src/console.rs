//! What Veil says to whoever started it, who may not be there any more: a terminal can be closed,
//! and the program at the other end of a pipe can end. `println!` and `eprintln!` end this program
//! then, and with it all that is on screen.

use std::fmt::Arguments;
use std::io::{self, IsTerminal, Write};

/// `println!` for whoever may be gone.
#[macro_export]
macro_rules! say {
    ($($words:tt)*) => {
        $crate::console::say(::std::format_args!($($words)*))
    };
}

/// `eprintln!` for whoever may be gone, with the name of the program in front.
#[macro_export]
macro_rules! complain {
    ($($words:tt)*) => {
        $crate::console::complain(::std::format_args!($($words)*))
    };
}

#[doc(hidden)]
pub fn say(words: Arguments<'_>) {
    let _ = writeln!(io::stdout(), "{words}");
}

#[doc(hidden)]
pub fn complain(words: Arguments<'_>) {
    // In one piece, or it would be mixed with what others write there at the same time.
    let _ = io::stderr().write_all(format!("veil: {words}\n").as_bytes());
}

/// Whether somebody reads at a terminal what is said here. A compositor that was started in one
/// hands it on to every program that a shortcut runs, and nobody looks at it there.
pub fn is_read() -> bool {
    let complaints = io::stderr();
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;

        complaints.is_terminal() && has_the_foreground(complaints.as_raw_fd())
    }
    #[cfg(not(unix))]
    complaints.is_terminal()
}

/// Whether the terminal waits for this program, and not for another that was started in it.
#[cfg(unix)]
fn has_the_foreground(terminal: i32) -> bool {
    // SAFETY: both only ask, and tell with a number that nothing has when there is no answer.
    #[allow(unsafe_code)]
    unsafe {
        libc::tcgetpgrp(terminal) == libc::getpgrp()
    }
}

#[cfg(target_os = "linux")]
pub use far_end::watch;

/// Rune prints as well, and does it with `eprintln!`.
#[cfg(target_os = "linux")]
mod far_end {
    use std::fs::File;
    use std::io::{self, IsTerminal};
    use std::mem::ManuallyDrop;
    use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
    use std::thread;

    use rustix::event::{PollFd, PollFlags, poll};
    use rustix::fs::{FileType, fstat};
    use rustix::io::{Errno, dup2};

    /// From now on, complaints go nowhere once there is nobody to read them. Where results go is
    /// left alone: whoever writes a picture there has to know that nobody took it.
    ///
    /// There must not be variables of the environment to set any more, since this starts a thread.
    pub fn watch() {
        let complaints = io::stderr();
        if !can_end(complaints.as_fd()) {
            return;
        }
        let Ok(nowhere) = File::options().write(true).open("/dev/null") else {
            return;
        };
        let _ = thread::Builder::new()
            .name("veil-console".into())
            .spawn(move || wait_for_the_end(complaints.as_fd(), &nowhere));
    }

    /// Whether there is somebody at the other end who can go away: not with a file, nor with the
    /// journal of the system.
    pub(super) fn can_end(place: BorrowedFd<'_>) -> bool {
        let is_pipe = fstat(place)
            .is_ok_and(|about| FileType::from_raw_mode(about.st_mode) == FileType::Fifo);
        is_pipe || place.is_terminal()
    }

    /// Point `place` to `nowhere` as soon as nobody reads it.
    pub(super) fn wait_for_the_end(place: BorrowedFd<'_>, nowhere: &File) {
        // The end is told without asking for anything.
        let mut told = [PollFd::from_borrowed_fd(place, PollFlags::empty())];
        loop {
            match poll(&mut told, None) {
                Err(Errno::INTR) => {}
                Err(_) => return,
                Ok(_) => break,
            }
        }
        // SAFETY: the number is that of something open, and stays so: it is put back to use at
        // once and never closed here.
        #[allow(unsafe_code)]
        let place = unsafe { OwnedFd::from_raw_fd(place.as_raw_fd()) };
        let _ = dup2(nowhere, &mut ManuallyDrop::new(place));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::fs::File;
    use std::os::fd::AsFd;
    use std::thread;

    use rustix::io::{Errno, write};
    use rustix::pipe::pipe;

    use super::far_end::{can_end, wait_for_the_end};

    #[test]
    fn what_nobody_reads_any_more_goes_nowhere() {
        let nowhere = File::options().write(true).open("/dev/null").unwrap();
        assert!(!can_end(nowhere.as_fd()));
        let (reader, writer) = pipe().unwrap();
        assert!(can_end(writer.as_fd()));

        thread::scope(|scope| {
            let watching = scope.spawn(|| wait_for_the_end(writer.as_fd(), &nowhere));
            assert_eq!(write(&writer, b"read"), Ok(4));
            assert!(!watching.is_finished());
            drop(reader);
            watching.join().unwrap();
        });
        assert_eq!(write(&writer, b"not read"), Ok(8));

        let (reader, unwatched) = pipe().unwrap();
        drop(reader);
        assert_eq!(write(&unwatched, b"not read"), Err(Errno::PIPE));
    }
}
