//! Running the programs Veil leans on: ffmpeg, tesseract, curl, wl-paste and the like. None of
//! them can keep it waiting for ever, fill its memory or stay behind once it is of no use, or once
//! Veil is gone.

use std::ffi::OsStr;
use std::io::{self, ErrorKind, PipeReader, PipeWriter, Read, Write};
#[cfg(unix)]
use std::os::fd::AsFd as Open;
#[cfg(windows)]
use std::os::windows::io::AsHandle as Open;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use thiserror::Error;

/// How often to look whether it has ended or was called off.
const BEAT: Duration = Duration::from_millis(15);
/// What it left running may keep its output open. Where nobody can tell whether all of it has been
/// read, that is not waited for longer than this.
const LEFTOVERS_LIMIT: Duration = if cfg!(target_os = "linux") {
    Duration::MAX
} else {
    Duration::from_millis(250)
};
/// How much of what it complains about is kept: the end, which tells why it gave up.
const COMPLAINT_LIMIT: usize = 4096;

/// How many pieces of what it says may wait to be heard. It waits when there are more.
const PIECES_WAITING: usize = 16;

type OnLine<'a> = Box<dyn FnMut(&str) + 'a>;
type OnPiece<'a> = Box<dyn FnMut(&[u8]) + 'a>;

/// A program to be run to its end.
pub struct Run<'a> {
    command: Command,
    name: String,
    input: Option<Arc<[u8]>>,
    limit: Duration,
    most: usize,
    stop: Option<Stop>,
    on_line: Option<OnLine<'a>>,
    on_piece: Option<OnPiece<'a>>,
}

/// Calls off whatever runs with it, from any thread.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<Flag>);

#[derive(Debug, Default)]
struct Flag {
    called_off: AtomicBool,
    until: Option<Instant>,
    whole: Option<Stop>,
}

impl Stop {
    /// One for a part of what runs with this one. It ends with the rest, or before on its own.
    pub fn part(&self) -> Self {
        Self(Arc::new(Flag {
            whole: Some(self.clone()),
            ..Flag::default()
        }))
    }

    /// The same for a part that may take that long and no longer.
    pub fn part_for(&self, limit: Duration) -> Self {
        Self(Arc::new(Flag {
            until: Instant::now().checked_add(limit),
            whole: Some(self.clone()),
            ..Flag::default()
        }))
    }

    pub fn call_off(&self) {
        self.0.called_off.store(true, Ordering::Relaxed);
    }

    pub fn is_called_off(&self) -> bool {
        self.is_itself_called_off() || self.0.whole.as_ref().is_some_and(Self::is_called_off)
    }

    /// Whether this part was, and not only the rest with it.
    pub fn is_itself_called_off(&self) -> bool {
        let is_over = |until: Instant| Instant::now() >= until;
        self.0.called_off.load(Ordering::Relaxed) || self.0.until.is_some_and(is_over)
    }
}

#[derive(Debug, Error)]
pub enum RunError {
    #[error("{0} is not installed")]
    Missing(String),
    #[error("{program} could not be started: {reason}")]
    NotStarted { program: String, reason: String },
    #[error("{program} did not finish in {} s", limit.as_secs_f32().ceil())]
    TooSlow { program: String, limit: Duration },
    #[error("{0} gave more than Veil can take")]
    TooMuch(String),
    #[error("{0} was called off")]
    CalledOff(String),
    #[error("{program}: {reason}")]
    Failed {
        program: String,
        code: Option<i32>,
        reason: String,
    },
}

/// Leave the processor to whoever else wants it, and do not outlive the process that started this
/// one to help it.
#[cfg(target_os = "linux")]
pub fn step_aside() {
    use rustix::process::{Signal, nice, set_parent_process_death_signal};
    // It is as good without them, only not as polite.
    let _ = set_parent_process_death_signal(Some(Signal::KILL));
    let _ = nice(10);
}

impl<'a> Run<'a> {
    pub fn new(program: impl AsRef<OsStr>) -> Self {
        Self::of(Command::new(program))
    }

    /// Of a command with everything already set, but for where its input and output go.
    pub fn of(command: Command) -> Self {
        let program = std::path::Path::new(command.get_program());
        let name = program
            .file_name()
            .unwrap_or(command.get_program())
            .to_string_lossy()
            .into_owned();
        Self {
            command,
            name,
            input: None,
            limit: Duration::from_secs(30),
            most: 64 << 20,
            stop: None,
            on_line: None,
            on_piece: None,
        }
    }

    pub fn args<S: AsRef<OsStr>>(mut self, args: impl IntoIterator<Item = S>) -> Self {
        self.command.args(args);
        self
    }

    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.command.arg(arg);
        self
    }

    pub fn env(mut self, name: &str, value: impl AsRef<OsStr>) -> Self {
        self.command.env(name, value);
        self
    }

    /// What it gets to read. Otherwise that is nothing.
    pub fn input(mut self, bytes: impl Into<Arc<[u8]>>) -> Self {
        self.input = Some(bytes.into());
        self
    }

    /// How long it may take.
    pub fn limit(mut self, limit: Duration) -> Self {
        self.limit = limit;
        self
    }

    /// How many bytes it may write out.
    pub fn at_most(mut self, bytes: usize) -> Self {
        self.most = bytes;
        self
    }

    /// Let `stop` end it before its time.
    pub fn unless(mut self, stop: &Stop) -> Self {
        self.stop = Some(stop.clone());
        self
    }

    /// Hear every line it writes out as it comes, which is how some tell how far they are.
    pub fn each_line(mut self, on_line: impl FnMut(&str) + 'a) -> Self {
        self.on_line = Some(Box::new(on_line));
        self
    }

    /// Take all it writes out as it comes. It is not kept, and however much it is, there is never
    /// more than a megabyte of it: the program has to wait for `on_piece`.
    pub fn each_piece(mut self, on_piece: impl FnMut(&[u8]) + 'a) -> Self {
        self.on_piece = Some(Box::new(on_piece));
        self
    }

    /// What it wrote out, once it ends well.
    pub fn output(mut self) -> Result<Vec<u8>, RunError> {
        crate::hide_console(&mut self.command);
        #[cfg(target_os = "linux")]
        end_with_this_thread(&mut self.command, rustix::process::Signal::KILL);
        self.command
            .stdin(if self.input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Nothing is written to this one: it closes once the program has ended.
        let started = io::pipe().and_then(|ends| Ok((start(&mut self.command)?, ends)));
        let (mut child, (ended, running)) = started.map_err(|err| match err.kind() {
            ErrorKind::NotFound => RunError::Missing(self.name.clone()),
            _ => RunError::NotStarted {
                program: self.name.clone(),
                reason: err.to_string(),
            },
        })?;
        #[cfg(target_os = "windows")]
        crate::windows::end_with_veil(&child);
        if let (Some(input), Some(mut pipe)) = (self.input.take(), child.stdin.take()) {
            // It may well stop reading before the end. How it ends tells whether that was right.
            thread::spawn(move || pipe.write_all(&input));
        }
        let (tell, told) = mpsc::sync_channel(PIECES_WAITING);
        let ended = Arc::new(ended);
        pass_on(
            child.stdout.take(),
            &ended,
            tell.clone(),
            Heard::Said,
            Some(Heard::SaidAll),
        );
        pass_on(child.stderr.take(), &ended, tell, Heard::Complained, None);

        let listened = self.listen(&mut child, running, &told);
        if listened.is_err() {
            end(&mut child);
        }
        let (status, said, complaint) = listened?;
        if status.success() {
            return Ok(said);
        }
        let complaint = String::from_utf8_lossy(&complaint);
        Err(RunError::Failed {
            reason: why(&self.name, complaint.lines()).unwrap_or_else(|| status.to_string()),
            program: self.name,
            code: status.code(),
        })
    }

    /// The same as text, with what is not UTF-8 replaced.
    pub fn text(self) -> Result<String, RunError> {
        self.output()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }

    fn listen(
        &mut self,
        child: &mut Child,
        running: PipeWriter,
        told: &mpsc::Receiver<Heard>,
    ) -> Result<(ExitStatus, Vec<u8>, Vec<u8>), RunError> {
        let until = Instant::now() + self.limit;
        let (mut said, mut complaint, mut line) = (Vec::new(), Vec::new(), Vec::new());
        let mut said_all = false;
        let mut running = Some(running);
        let mut ended: Option<(ExitStatus, Duration)> = None;
        loop {
            // It ends at any moment once it has nothing more to say.
            let beat = if said_all { BEAT / 15 } else { BEAT };
            let heard = told.recv_timeout(beat);
            if self.stop.as_ref().is_some_and(Stop::is_called_off) {
                return Err(RunError::CalledOff(self.name.clone()));
            }
            // Whether it has closed its output for good, unless it has just said something.
            let silent = match heard {
                Ok(Heard::SaidAll) => {
                    said_all = true;
                    Some(false)
                }
                Ok(Heard::Said(bytes)) => {
                    if let Some(on_piece) = &mut self.on_piece {
                        on_piece(&bytes);
                    } else if said.len() + bytes.len() > self.most {
                        return Err(RunError::TooMuch(self.name.clone()));
                    } else {
                        if let Some(on_line) = &mut self.on_line {
                            split_lines(&mut line, &bytes, on_line);
                        }
                        said.extend(bytes);
                    }
                    None
                }
                Ok(Heard::Complained(bytes)) => {
                    complaint.extend(bytes);
                    let excess = complaint.len().saturating_sub(COMPLAINT_LIMIT);
                    complaint.drain(..excess);
                    None
                }
                Err(RecvTimeoutError::Timeout) => Some(false),
                Err(RecvTimeoutError::Disconnected) => Some(true),
            };
            if silent.is_some() && ended.is_none() {
                let status = child.try_wait().map_err(|err| RunError::Failed {
                    program: self.name.clone(),
                    code: None,
                    reason: err.to_string(),
                })?;
                if let Some(status) = status {
                    ended = Some((status, Duration::ZERO));
                    drop(running.take());
                }
            }
            // How long it has been quiet since, in turns of this thread: on a busy computer those
            // that read may not have had theirs.
            if let Some((_, quiet)) = &mut ended {
                *quiet = silent.map_or(Duration::ZERO, |_| *quiet + beat);
            }
            match ended {
                // What it left running may still complain, which tells nothing about how it went.
                Some((status, quiet))
                    if silent == Some(true)
                        || (said_all && status.success())
                        || quiet > LEFTOVERS_LIMIT =>
                {
                    if let (Some(on_line), false) = (&mut self.on_line, line.is_empty()) {
                        on_line(&String::from_utf8_lossy(&line));
                    }
                    return Ok((status, said, complaint));
                }
                // It has nothing more to say, and goes at any moment.
                None if silent == Some(true) => thread::sleep(Duration::from_millis(1)),
                _ => {}
            }
            if Instant::now() >= until {
                return Err(RunError::TooSlow {
                    program: self.name.clone(),
                    limit: self.limit,
                });
            }
        }
    }
}

enum Heard {
    Said(Vec<u8>),
    /// It has closed its output.
    SaidAll,
    Complained(Vec<u8>),
}

/// Pass on all that comes out of `pipe`, until there is no more or nobody listens.
fn pass_on(
    pipe: Option<impl Read + Open + Send + 'static>,
    ended: &Arc<PipeReader>,
    tell: SyncSender<Heard>,
    kind: fn(Vec<u8>) -> Heard,
    closed: Option<Heard>,
) {
    let Some(mut pipe) = pipe else { return };
    let ended = Arc::clone(ended);
    thread::spawn(move || {
        let mut chunk = vec![0; 64 << 10];
        while may_have_more(&pipe, &ended) {
            match pipe.read(&mut chunk) {
                Ok(0) => {
                    if let Some(closed) = closed {
                        let _ = tell.send(closed);
                    }
                    return;
                }
                Ok(read) => {
                    if tell.send(kind(chunk[..read].to_vec())).is_err() {
                        return;
                    }
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    });
}

/// Wait until something can be read from `pipe`, or it closes. `false` when it is empty and the
/// program has `ended`: what that left running may keep it open for as long as it likes.
#[cfg(target_os = "linux")]
fn may_have_more(pipe: &impl Open, ended: &PipeReader) -> bool {
    use rustix::event::{PollFd, PollFlags, poll};

    let watched = [pipe.as_fd(), ended.as_fd()];
    let mut watched = watched.map(|end| PollFd::from_borrowed_fd(end, PollFlags::IN));
    let looked = rustix::io::retry_on_intr(|| poll(&mut watched, None));
    looked.is_err() || !watched[0].revents().is_empty()
}

/// Only reading tells.
#[cfg(not(target_os = "linux"))]
fn may_have_more(_: &impl Open, _: &PipeReader) -> bool {
    true
}

/// ffmpeg ends the lines it writes over with a carriage return.
pub(crate) fn split_lines(line: &mut Vec<u8>, bytes: &[u8], on_line: &mut dyn FnMut(&str)) {
    for &byte in bytes {
        if byte != b'\n' && byte != b'\r' {
            line.push(byte);
        } else if !line.is_empty() {
            on_line(&String::from_utf8_lossy(line));
            line.clear();
        }
    }
}

/// Start it, even if it was installed after Veil was started.
fn start(command: &mut Command) -> std::io::Result<Child> {
    match command.spawn() {
        #[cfg(target_os = "windows")]
        Err(err) if err.kind() == ErrorKind::NotFound && crate::windows::path::refresh() => {
            command.spawn()
        }
        started => started,
    }
}

/// Have `signal` end it when this thread ends, or Veil with it, and nothing before that which is
/// meant for Veil, as Ctrl+C in a terminal.
#[cfg(target_os = "linux")]
pub(crate) fn end_with_this_thread(command: &mut Command, signal: rustix::process::Signal) {
    use std::os::unix::process::CommandExt;

    use rustix::process::{getpid, getppid, set_parent_process_death_signal};

    let veil = getpid();
    command.process_group(0);
    // SAFETY: between fork and exec this only makes system calls, and does not allocate.
    #[allow(unsafe_code)]
    unsafe {
        command.pre_exec(move || {
            // A script that has Veil go on in the background has it ignore this one, and all that it
            // starts with it.
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            set_parent_process_death_signal(Some(signal))?;
            // Too late for that if Veil ended just before.
            if getppid() == Some(veil) {
                Ok(())
            } else {
                Err(ErrorKind::BrokenPipe.into())
            }
        });
    }
}

/// End it for good, along with whatever it started.
pub(crate) fn end(child: &mut Child) {
    #[cfg(target_os = "linux")]
    if let Some(group) = rustix::process::Pid::from_raw(child.id() as i32) {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Why `program` gave up, out of all it complained about. ffmpeg begins with the cause and goes on
/// with what comes of it, while most others end with it.
pub(crate) fn why<'a>(
    program: &str,
    lines: impl DoubleEndedIterator<Item = &'a str>,
) -> Option<String> {
    let mut lines = lines.map(without_tags).filter(|line| !line.is_empty());
    let line = if program.starts_with("ff") {
        lines.next()
    } else {
        lines.next_back()
    }?;
    Some(line.chars().take(300).collect())
}

/// Without the `[mp4 @ 0x55d0]` that ffmpeg and those built on it put before what they say.
fn without_tags(line: &str) -> &str {
    let mut line = line.trim();
    while let Some((_, rest)) = line
        .strip_prefix('[')
        .and_then(|line| line.split_once("] "))
    {
        line = rest.trim_start();
    }
    line
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Run<'static> {
        Run::new("sh").args(["-c", script])
    }

    #[test]
    fn what_goes_in_comes_out() {
        let much = vec![b'x'; 3 << 20];
        assert_eq!(Run::new("cat").input(much.clone()).output().unwrap(), much);
        assert_eq!(sh("printf 'one two'").text().unwrap(), "one two");
        // It ends without having read everything, and that is its own business.
        assert_eq!(sh("head -c 3").input(much).text().unwrap(), "xxx");
    }

    #[test]
    fn a_failure_says_why() {
        let err = sh("echo first >&2; echo 'no such codec' >&2; exit 3")
            .output()
            .unwrap_err();
        assert!(
            matches!(&err, RunError::Failed { code: Some(3), reason, .. } if reason == "no such codec"),
            "{err}"
        );
        let ffmpeg = "[out#0/mp4 @ 0x5a] [IO @ 0x5b] No space left on device\nConversion failed!\n";
        assert_eq!(
            why("ffmpeg", ffmpeg.lines()).as_deref(),
            Some("No space left on device")
        );
        assert_eq!(why("ffmpeg", "\n".lines()), None);
        assert_eq!(
            sh("exit 4").output().unwrap_err().to_string(),
            "sh: exit status: 4"
        );
        let err = Run::new("veil-no-such-program").output().unwrap_err();
        assert_eq!(err.to_string(), "veil-no-such-program is not installed");
    }

    #[test]
    fn nothing_is_waited_for_beyond_its_limit() {
        let started = Instant::now();
        // The second one would go on by itself if only the shell was ended.
        let err = sh("sleep 60 & sleep 60")
            .limit(Duration::from_millis(80))
            .output()
            .unwrap_err();
        assert!(matches!(err, RunError::TooSlow { .. }), "{err}");
        // Not even when it never stops talking.
        let err = sh("while :; do echo x; done")
            .limit(Duration::from_millis(80))
            .output()
            .unwrap_err();
        assert!(matches!(err, RunError::TooSlow { .. }), "{err}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn it_can_be_called_off() {
        let stop = Stop::default();
        let caller = stop.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(40));
            caller.call_off();
        });
        let err = sh("sleep 60").unless(&stop).output().unwrap_err();
        assert!(matches!(err, RunError::CalledOff(_)), "{err}");
    }

    #[test]
    fn nothing_is_heard_of_what_was_called_off() {
        let stop = Stop::default();
        stop.call_off();
        let mut heard = 0;
        let run = sh("echo x; exec sleep 60").unless(&stop);
        let err = run.each_piece(|_| heard += 1).output().unwrap_err();
        assert!(matches!(err, RunError::CalledOff(_)), "{err}");
        assert_eq!(heard, 0);
    }

    #[test]
    fn a_part_may_have_a_limit_of_its_own() {
        let whole = Stop::default();
        let (short, long) = (
            whole.part_for(Duration::ZERO),
            whole.part_for(Duration::MAX),
        );
        assert!(short.is_called_off() && !long.is_called_off() && !whole.is_called_off());
        whole.call_off();
        assert!(long.is_called_off() && !long.is_itself_called_off());
    }

    #[test]
    fn a_part_is_called_off_with_the_whole_and_not_the_other_way_round() {
        let whole = Stop::default();
        let (one, other) = (whole.part(), whole.part());
        one.call_off();
        assert!(one.is_called_off());
        assert!(!other.is_called_off() && !whole.is_called_off());
        whole.call_off();
        assert!(other.is_called_off());
        assert!(whole.part().is_called_off());
    }

    #[test]
    fn too_much_is_not_taken() {
        let err = sh("cat /dev/zero").at_most(1 << 20).output().unwrap_err();
        assert!(matches!(err, RunError::TooMuch(_)), "{err}");
    }

    #[test]
    fn nothing_is_lost_however_slowly_it_is_taken() {
        let mut taken = 0;
        // It has ended long before the last of this is heard, which is more than what waits.
        let said = sh("head -c 2000000 /dev/zero")
            .at_most(0)
            .each_piece(|piece| {
                taken += piece.len();
                thread::sleep(Duration::from_millis(20));
            })
            .output();
        assert!(said.unwrap().is_empty());
        assert_eq!(taken, 2_000_000);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn it_ends_with_the_thread_that_runs_it() {
        let mut command = Command::new("sleep");
        end_with_this_thread(command.arg("60"), rustix::process::Signal::KILL);
        // The thread is gone as soon as it has started it.
        let mut child = thread::spawn(move || command.spawn().unwrap())
            .join()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < until, "it was left behind");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn what_it_leaves_running_is_not_waited_for() {
        // `wl-copy` is like the second, whose copy of itself could complain until something else is
        // copied.
        for (script, said) in [
            ("sleep 20 & echo done", "done\n"),
            ("sleep 20 >/dev/null &", ""),
        ] {
            let times = (0..8).map(|_| {
                let started = Instant::now();
                assert_eq!(sh(script).text().unwrap(), said);
                started.elapsed()
            });
            let quickest = times.min().unwrap();
            assert!(quickest < Duration::from_millis(200), "{quickest:?}");
        }
    }

    /// On a busy computer it may be long gone when its output is looked at for the first time.
    #[test]
    #[cfg(target_os = "linux")]
    fn what_it_said_is_read_however_late() {
        let (mut said, mut says) = io::pipe().unwrap();
        let (ended, running) = io::pipe().unwrap();
        says.write_all(b"x").unwrap();
        drop(running);
        assert!(may_have_more(&said, &ended));
        said.read_exact(&mut [0]).unwrap();
        // Something that it left running could still say more.
        assert!(!may_have_more(&said, &ended));
        drop(says);
        assert!(may_have_more(&said, &ended), "reading tells the end");
    }

    #[test]
    fn lines_are_heard_as_they_come() {
        let mut lines = Vec::new();
        sh("printf 'frame=1\\rframe=2\\nend'")
            .each_line(|line| lines.push(line.to_string()))
            .output()
            .unwrap();
        assert_eq!(lines, ["frame=1", "frame=2", "end"]);
    }
}
