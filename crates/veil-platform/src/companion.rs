//! A program that goes on until it is told to stop, such as a screen recorder. It ends when Veil
//! does, however that comes about.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, PipeReader, Read};
#[cfg(target_os = "windows")]
use std::process::ChildStdin;
use std::process::{Child, Command, ExitStatus, Stdio};
#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::programs::{self, RunError};

/// How much of what it says is kept: enough for all it tells while it starts.
const LINES_KEPT: usize = 120;

pub(crate) struct Companion {
    name: String,
    shared: Arc<Shared>,
    /// Told to whoever has its `Input`.
    #[cfg(target_os = "windows")]
    is_enough: Arc<AtomicBool>,
}

/// What a program is given to work on, until that is enough.
#[cfg(target_os = "windows")]
pub(crate) struct Input {
    pipe: ChildStdin,
    is_enough: Arc<AtomicBool>,
}

#[cfg(target_os = "windows")]
impl Input {
    pub fn is_enough(&self) -> bool {
        self.is_enough.load(Ordering::Relaxed)
    }

    /// Fails once the program is gone.
    pub fn give(&mut self, bytes: &[u8]) -> io::Result<()> {
        io::Write::write_all(&mut self.pipe, bytes)
    }
}

struct Shared {
    child: Mutex<Child>,
    /// The last lines it wrote, with when they came.
    said: Mutex<VecDeque<(SystemTime, String)>>,
    /// Told whenever it says something, and when it ends.
    news: Condvar,
}

impl Companion {
    pub fn start(command: Command) -> Result<Self, RunError> {
        // On Windows it is told to stop through its input.
        let input = if cfg!(windows) {
            Stdio::piped()
        } else {
            Stdio::null()
        };
        Self::start_with(command, input)
    }

    /// Start it with `input` for its input.
    pub fn start_with(mut command: Command, input: Stdio) -> Result<Self, RunError> {
        command.stdin(input);
        let name = std::path::Path::new(command.get_program())
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let not_started = |err: io::Error| match err.kind() {
            ErrorKind::NotFound => RunError::Missing(name.clone()),
            _ => RunError::NotStarted {
                program: name.clone(),
                reason: err.to_string(),
            },
        };
        let (tell, started) = mpsc::channel();
        // On Linux the program ends with the thread that started it, so that thread stays with it.
        thread::Builder::new()
            .name("veil-companion".into())
            .spawn(move || match spawn(command) {
                Ok((child, output)) => {
                    let shared = Arc::new(Shared {
                        child: Mutex::new(child),
                        said: Mutex::default(),
                        news: Condvar::new(),
                    });
                    let _ = tell.send(Ok(Arc::clone(&shared)));
                    shared.listen(output);
                    while !shared.has_ended() {
                        thread::sleep(Duration::from_millis(10));
                    }
                    shared.news.notify_all();
                }
                Err(err) => {
                    let _ = tell.send(Err(err));
                }
            })
            .map_err(not_started)?;
        let shared = started
            .recv()
            .unwrap_or_else(|_| Err(ErrorKind::BrokenPipe.into()))
            .map_err(not_started)?;
        Ok(Self {
            name,
            shared,
            #[cfg(target_os = "windows")]
            is_enough: Arc::default(),
        })
    }

    /// Have it work on what is given to it. It ends once it is through with that.
    #[cfg(target_os = "windows")]
    pub fn input(&self) -> Option<Input> {
        Some(Input {
            pipe: lock(&self.shared.child).stdin.take()?,
            is_enough: Arc::clone(&self.is_enough),
        })
    }

    /// When it first said something with `words` in it.
    pub fn when_said(&self, words: &str) -> Option<SystemTime> {
        let said = lock(&self.shared.said);
        let line = said.iter().find(|(_, line)| line.contains(words))?;
        Some(line.0)
    }

    /// The first thing it said with `words` in it.
    #[cfg(target_os = "windows")]
    pub fn line_with(&self, words: &str) -> Option<String> {
        let said = lock(&self.shared.said);
        let line = said.iter().find(|(_, line)| line.contains(words))?;
        Some(line.1.clone())
    }

    pub fn has_ended(&self) -> bool {
        self.shared.has_ended()
    }

    /// Wait until it says something new or ends, but for `limit` at most.
    pub fn wait_for_news(&self, limit: Duration) {
        let said = lock(&self.shared.said);
        if !self.has_ended() {
            let _ = self.shared.news.wait_timeout(said, limit);
        }
    }

    /// Whether it ends within `limit`.
    pub fn wait(&self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        while !self.has_ended() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            // What it left running can keep its output open after it has gone.
            self.wait_for_news(left.min(Duration::from_millis(100)));
        }
        true
    }

    /// Why it ended, in its own words if it did so for a reason.
    pub fn reason(&self) -> String {
        match self.shared.ended() {
            Some(status) if status.success() => format!("{} ended by itself", self.name),
            // Whatever it said last was not about this.
            Some(status) if status.code().is_none() => format!("{}: {status}", self.name),
            _ => self
                .last_words()
                .unwrap_or_else(|| format!("{} gave no reason", self.name)),
        }
    }

    /// The last thing it said that could be the reason for ending.
    pub fn last_words(&self) -> Option<String> {
        let said = lock(&self.shared.said);
        programs::why(&self.name, said.iter().map(|(_, line)| line.as_str()))
    }

    /// Once it has ended, wait for the last it said to arrive.
    #[cfg(all(test, unix))]
    pub fn wait_until_heard(&self) {
        let until = Instant::now() + Duration::from_secs(10);
        while Arc::strong_count(&self.shared) > 1 && Instant::now() < until {
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// For how long its threads have been ready to go on and had to wait for the processor, all
    /// taken together.
    #[cfg(target_os = "linux")]
    pub fn kept_waiting(&self) -> Duration {
        let threads = format!("/proc/{}/task", lock(&self.shared.child).id());
        let threads = std::fs::read_dir(threads).into_iter().flatten().flatten();
        let waited = threads.filter_map(|thread| {
            let told = std::fs::read_to_string(thread.path().join("schedstat")).ok()?;
            told.split(' ').nth(1)?.parse::<u64>().ok()
        });
        Duration::from_nanos(waited.sum())
    }

    /// Ask it to finish what it is doing and end.
    pub fn ask_to_stop(&self) {
        let mut child = lock(&self.shared.child);
        #[cfg(target_os = "linux")]
        if let Ok(None) = child.try_wait() {
            use rustix::process::{Pid, Signal, kill_process};
            let _ = kill_process(Pid::from_child(&child), Signal::INT);
        }
        #[cfg(target_os = "windows")]
        {
            self.is_enough.store(true, Ordering::Relaxed);
            if let Some(mut input) = child.stdin.take() {
                let _ = io::Write::write_all(&mut input, b"q\n");
            }
        }
    }

    pub fn kill(&self) {
        let mut child = lock(&self.shared.child);
        if let Ok(None) = child.try_wait() {
            programs::end(&mut child);
        }
    }
}

impl Drop for Companion {
    fn drop(&mut self) {
        self.kill();
    }
}

impl Shared {
    fn has_ended(&self) -> bool {
        !matches!(lock(&self.child).try_wait(), Ok(None))
    }

    /// How it ended, if it has.
    fn ended(&self) -> Option<ExitStatus> {
        lock(&self.child).try_wait().ok()?
    }

    /// Take in all it says, until it has nothing more to say.
    fn listen(&self, mut output: PipeReader) {
        let (mut chunk, mut line) = (vec![0; 8 << 10], Vec::new());
        loop {
            let read = match output.read(&mut chunk) {
                Ok(0) => return,
                Ok(read) => read,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return,
            };
            let now = SystemTime::now();
            programs::split_lines(&mut line, &chunk[..read], &mut |line| {
                let mut said = lock(&self.said);
                if said.len() == LINES_KEPT {
                    said.pop_front();
                }
                said.push_back((now, line.chars().take(1000).collect()));
            });
            self.news.notify_all();
        }
    }
}

/// Start it with both of its outputs in one.
fn spawn(mut command: Command) -> io::Result<(Child, PipeReader)> {
    let (output, its_end) = io::pipe()?;
    crate::hide_console(&mut command);
    #[cfg(target_os = "linux")]
    programs::end_with_this_thread(&mut command, rustix::process::Signal::INT);
    let child = command
        .stdout(its_end.try_clone()?)
        .stderr(its_end)
        .spawn()?;
    #[cfg(target_os = "windows")]
    crate::windows::end_with_veil(&child);
    // `command` has the other end of the output, and goes here. The output would never end with it.
    Ok((child, output))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs::{self, File};

    use super::*;
    use crate::ffmpeg::samples::Folder;
    use crate::ffmpeg::words;

    fn sh(script: &str) -> Companion {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        Companion::start(command).unwrap()
    }

    fn wait_for(what: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        while !what() {
            assert!(Instant::now() < until, "it never came");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn what_it_says_is_heard_as_it_comes() {
        let program = sh("echo ready; sleep 60");
        wait_for(|| program.when_said("ready").is_some());
        assert!(!program.has_ended());
        assert!(program.when_said("steady").is_none());
        program.kill();
        assert!(program.has_ended());
    }

    #[test]
    fn it_can_be_given_a_file_to_write_into() {
        let folder = Folder::new();
        let path = folder.file("kept");
        let mut command = Command::new("sh");
        command.args(["-c", "echo this >&0; echo that"]);
        let file = File::create(&path).unwrap();
        let program = Companion::start_with(command, file.into()).unwrap();
        assert!(program.wait(Duration::from_secs(10)));
        program.wait_until_heard();
        assert_eq!(fs::read_to_string(&path).unwrap(), "this\n");
        assert!(program.when_said("that").is_some());
        assert!(program.when_said("this").is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn it_is_known_for_how_long_it_was_kept_waiting() {
        use libc::{CPU_ISSET, CPU_SET, CPU_SETSIZE, cpu_set_t};
        const SIZE: usize = size_of::<cpu_set_t>();
        const A_WHILE: Duration = Duration::from_secs(1);
        let idle = sh("sleep 60");
        // Sixteen threads that all want the same processor. What a thread starts gets no more than
        // it has itself.
        let start = || {
            // SAFETY: a set is nothing but bits, and the calls keep to the one they are given.
            #[allow(unsafe_code)]
            unsafe {
                let (mut all, mut one): (cpu_set_t, cpu_set_t) = std::mem::zeroed();
                assert_eq!(libc::sched_getaffinity(0, SIZE, &mut all), 0);
                let last = (0..CPU_SETSIZE as usize).rfind(|cpu| CPU_ISSET(*cpu, &all));
                CPU_SET(last.unwrap(), &mut one);
                assert_eq!(libc::sched_setaffinity(0, SIZE, &one), 0);
            }
            let mut command = Command::new("ffmpeg");
            command.args(words("-v error -nostdin -f lavfi -i testsrc2=s=1280x720"));
            command.args(words("-c:v libx264 -threads 16 -f null -"));
            Companion::start(command).unwrap()
        };
        let busy = thread::spawn(start).join().unwrap();
        wait_for(|| busy.kept_waiting() > A_WHILE);
        assert!(idle.kept_waiting() < A_WHILE);
    }

    #[test]
    fn it_can_finish_when_asked_to_stop() {
        // A shell would not hear it when the tests run in the background of another.
        let mut command = Command::new("ffmpeg");
        command.args([
            "-nostdin", "-re", "-f", "lavfi", "-i", "testsrc2", "-f", "null", "-",
        ]);
        let program = Companion::start(command).unwrap();
        wait_for(|| program.when_said("Output #0").is_some());
        program.ask_to_stop();
        assert!(program.wait(Duration::from_secs(10)));
        wait_for(|| program.when_said("Exiting normally").is_some());
    }

    #[test]
    fn the_reason_it_gives_is_kept() {
        let reason = |script| {
            let program = sh(script);
            assert!(program.wait(Duration::from_secs(10)));
            program.wait_until_heard();
            program.reason()
        };
        assert_eq!(
            reason("echo starting; echo 'no such screen' >&2; exit 3"),
            "no such screen"
        );
        assert_eq!(reason("exit 3"), "sh gave no reason");
        assert_eq!(reason("echo 'all is well'"), "sh ended by itself");
        assert_eq!(reason("kill -9 $$"), "sh: signal: 9 (SIGKILL)");
        assert_eq!(
            Companion::start(Command::new("veil-no-such-program"))
                .err()
                .unwrap()
                .to_string(),
            "veil-no-such-program is not installed"
        );
    }

    #[test]
    fn it_ends_when_nobody_keeps_it() {
        let program = sh("echo ready; exec sleep 60");
        wait_for(|| program.when_said("ready").is_some());
        let shared = Arc::downgrade(&program.shared);
        drop(program);
        // Its thread lets go of it only after it has ended.
        wait_for(|| shared.strong_count() == 0);
    }

    #[test]
    fn waiting_ends_with_the_limit() {
        let program = sh("sleep 60");
        assert!(!program.wait(Duration::from_millis(30)));
    }
}
