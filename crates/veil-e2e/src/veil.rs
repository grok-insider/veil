//! The program under test: a resident daemon with its own config, and the CLI that talks to it.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{PipeReader, Read, pipe};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use veil_ipc::{Request, Response, StatusReport};

use crate::session::Home;

/// The `veil` command as someone living in `home` runs it.
#[derive(Clone)]
pub struct Cli {
    binary: PathBuf,
    home: Home,
    changes: Vec<(&'static str, Option<OsString>)>,
}

impl Cli {
    pub fn new(binary: &Path, home: &Home) -> Self {
        Self {
            binary: binary.to_path_buf(),
            home: home.clone(),
            changes: Vec::new(),
        }
    }

    /// The same with a variable of its environment set.
    pub fn with(mut self, name: &'static str, value: impl Into<OsString>) -> Self {
        self.changes.push((name, Some(value.into())));
        self
    }

    /// The same with a variable missing from its environment.
    pub fn without(mut self, name: &'static str) -> Self {
        self.changes.push((name, None));
        self
    }

    /// Have the shell script `body` stand in for the program called `name`. The script knows the
    /// process that runs the tests as `$TESTS`, so as not to go on without it.
    pub fn with_fake(self, name: &str, body: &str) -> Self {
        let folder = self.home.join("bin");
        fs::create_dir_all(&folder).expect("folder for fakes");
        let path = folder.join(name);
        let tests = std::process::id();
        fs::write(&path, format!("#!/bin/sh\nTESTS={tests}\n{body}\n")).expect("fake program");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .expect("fake program can be run");
        let mut search = folder.into_os_string();
        search.push(":");
        search.push(std::env::var_os("PATH").unwrap_or_default());
        self.with("PATH", search)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.binary);
        command
            .args(args)
            .envs(self.home.env())
            .stdin(Stdio::null());
        for (name, value) in &self.changes {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        command
    }

    pub fn start(&self, args: &[&str]) -> Started {
        self.start_with(args, Stdio::piped())
    }

    /// The same with whoever was to read what it prints gone already.
    pub fn start_unread(&self, args: &[&str]) -> Started {
        let (reader, writer) = pipe().expect("a pipe");
        drop(reader);
        self.start_with(args, writer.into())
    }

    fn start_with(&self, args: &[&str], stdout: Stdio) -> Started {
        let mut child = self
            .command(args)
            .stdout(stdout)
            .stderr(Stdio::piped())
            .spawn()
            .expect("veil runs");
        let out = child.stdout.take().map(read_all);
        let err = read_all(child.stderr.take().expect("piped"));
        Started {
            child,
            out,
            err,
            line: args.join(" "),
        }
    }

    /// Run it as a key binding would. One that is still running after a few seconds is killed and
    /// reported as failed.
    pub fn run(&self, args: &[&str]) -> Output {
        self.start(args).finish(Duration::from_secs(10))
    }
}

fn read_all(mut from: impl Read + Send + 'static) -> JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut all = Vec::new();
        let _ = from.read_to_end(&mut all);
        all
    })
}

/// A `veil` command that may still be running.
pub struct Started {
    child: Child,
    out: Option<JoinHandle<Vec<u8>>>,
    err: JoinHandle<Vec<u8>>,
    line: String,
}

impl Started {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// What it said and how it ended, killing it when that takes longer than `limit`.
    pub fn finish(mut self, limit: Duration) -> Output {
        let hung = !wait_until(limit, || !self.is_running());
        if hung {
            let _ = self.child.kill();
        }
        let status = self.child.wait().expect("veil exits");
        let mut stderr = self.err.join().unwrap_or_default();
        if hung {
            stderr.extend(format!("`veil {}` never returned", self.line).bytes());
        }
        let stdout = self.out.and_then(|out| out.join().ok());
        Output {
            status,
            stdout: stdout.unwrap_or_default(),
            stderr,
        }
    }
}

/// Have what Veil draws with compiled, as it is wherever Veil was used before. Older versions only
/// do it as they draw.
pub fn warm_up(binary: &Path, root: &Path) {
    let cli = Cli::new(binary, &Home::create(root, "warm-up"));
    cli.start(&["warm-up"]).finish(Duration::from_secs(60));
}

/// What a command wrote where errors go, on one line.
pub fn complaint(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr)
        .trim()
        .replace('\n', " / ")
}

/// Whatever holds the daemon's place: the daemon of a scenario, or a command doing its own work
/// where there is none.
pub struct Daemon {
    cli: Cli,
    child: Option<Child>,
    log: PathBuf,
}

/// Memory of a process in KiB, from `smaps_rollup`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Memory {
    pub rss: u64,
    /// What the process made itself, in memory or swapped out. Pages of files do not count: they
    /// change with whoever else has the same file open.
    pub own: u64,
}

impl Daemon {
    /// Start `veil daemon` with `config` as its whole configuration file.
    pub fn start(cli: Cli, config: &str) -> Self {
        let mut daemon = Self::none(cli, config);
        daemon.begin();
        daemon
    }

    /// Start `veil daemon` as from a terminal that is closed when this gives back is dropped.
    pub fn in_a_terminal(cli: Cli, config: &str) -> (Self, PipeReader) {
        let mut daemon = Self::none(cli, config);
        let (terminal, writer) = pipe().expect("a pipe");
        let other = writer.try_clone().expect("a pipe");
        daemon.begin_with(writer.into(), other.into());
        (daemon, terminal)
    }

    /// Start `veil daemon` where there is none, with the same configuration.
    pub fn begin(&mut self) {
        let log = fs::File::create(&self.log).expect("log");
        self.begin_with(Stdio::null(), log.into());
    }

    fn begin_with(&mut self, stdout: Stdio, stderr: Stdio) {
        let child = self
            .cli
            .command(&["daemon"])
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .expect("veil daemon starts");
        self.child = Some(child);
        assert!(
            wait_until(Duration::from_secs(10), || self.status().is_some()),
            "daemon never answered: {}",
            self.log_text()
        );
    }

    /// End it at once, as a crash does.
    pub fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// No daemon at all, for the commands to manage by themselves.
    pub fn none(cli: Cli, config: &str) -> Self {
        fs::create_dir_all(cli.home.join(".config/veil")).expect("config dir");
        fs::write(cli.home.join(".config/veil/config.toml"), config).expect("config");
        let log = cli.home.join("daemon.log");
        Self {
            cli,
            child: None,
            log,
        }
    }

    pub fn pid(&self) -> u32 {
        self.child
            .as_ref()
            .expect("this scenario has a daemon")
            .id()
    }

    /// Pictures saved so far with the default `save_dir`.
    pub fn saved_files(&self) -> Vec<PathBuf> {
        let dir = self.cli.home.join("Pictures/Screenshots");
        let mut files: Vec<PathBuf> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        files
    }

    pub fn log_text(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }

    pub fn cli(&self, args: &[&str]) -> Output {
        self.cli.run(args)
    }

    pub fn start_cli(&self, args: &[&str]) -> Started {
        self.cli.start(args)
    }

    pub fn start_cli_unread(&self, args: &[&str]) -> Started {
        self.cli.start_unread(args)
    }

    /// End it as the system does when the session is over.
    pub fn terminate(&self) {
        let pid = rustix::process::Pid::from_raw(self.pid() as i32).expect("a process number");
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
    }

    pub fn send(&self, req: &Request) -> Option<Response> {
        veil_ipc::send(&veil_ipc::socket_path(), req, Duration::from_secs(3)).ok()
    }

    pub fn report(&self) -> Option<StatusReport> {
        match self.send(&Request::Status)? {
            Response::Status(report) => Some(*report),
            _ => None,
        }
    }

    /// `Some(busy)` while the daemon answers.
    pub fn status(&self) -> Option<bool> {
        self.report().map(|report| report.busy)
    }

    pub fn is_alive(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    pub fn wait_exit(&mut self, limit: Duration) -> Option<std::process::ExitStatus> {
        let child = self.child.as_mut()?;
        let mut status = None;
        wait_until(limit, || {
            status = child.try_wait().ok().flatten();
            status.is_some()
        });
        status
    }

    /// The processes it started that are still there.
    pub fn children(&self) -> Vec<u32> {
        children_of(self.pid())
    }

    pub fn memory(&self) -> Memory {
        memory_of(self.pid())
    }

    pub fn threads(&self) -> usize {
        count_dir(&format!("/proc/{}/task", self.pid()))
    }

    pub fn open_files(&self) -> usize {
        count_dir(&format!("/proc/{}/fd", self.pid()))
    }

    /// Open files grouped by what they are, e.g. `dmabuf` or `socket`, with how many of each.
    pub fn open_files_by_kind(&self) -> BTreeMap<String, usize> {
        let mut kinds = BTreeMap::new();
        for fd in fs::read_dir(format!("/proc/{}/fd", self.pid()))
            .into_iter()
            .flatten()
            .flatten()
        {
            let target = fs::read_link(fd.path())
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let kind = target
                .split(['[', ' '])
                .next()
                .unwrap_or_default()
                .trim_end_matches(':')
                .to_string();
            *kinds.entry(kind).or_insert(0) += 1;
        }
        kinds
    }

    pub fn cpu_ticks(&self) -> u64 {
        cpu_ticks_of(self.pid())
    }

    /// Whether the daemon uses next to no CPU for a moment, so it has caught up with its input.
    pub fn is_resting(&self) -> bool {
        let before = self.cpu_ticks();
        std::thread::sleep(Duration::from_millis(200));
        self.cpu_ticks() <= before + 1
    }

    /// Children that have exited but were never waited for.
    pub fn zombies(&self) -> Vec<String> {
        children_of(self.pid())
            .into_iter()
            .filter_map(|pid| {
                let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                let name = stat.split('(').nth(1)?.split(')').next()?.to_string();
                stat.rsplit(')')
                    .next()?
                    .trim_start()
                    .starts_with('Z')
                    .then_some(name)
            })
            .collect()
    }

    /// The programs called `name` that it has started and that still run.
    pub fn running(&self, name: &str) -> Vec<u32> {
        let mut running = children_of(self.pid());
        running.retain(|pid| {
            fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|comm| comm.trim() == name)
        });
        running
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.send(&Request::Shutdown);
        if self.wait_exit(Duration::from_secs(3)).is_none()
            && let Some(child) = &mut self.child
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// CPU time a program has used so far, in clock ticks (usually 10 ms each).
pub fn cpu_ticks_of(pid: u32) -> u64 {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let after = stat.rsplit(')').next().unwrap_or_default();
    let f: Vec<&str> = after.split_whitespace().collect();
    f.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
        + f.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
}

pub fn memory_of(pid: u32) -> Memory {
    let text = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default();
    let field = |name: &str| {
        text.lines()
            .find(|l| l.starts_with(name))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
    };
    Memory {
        rss: field("Rss:"),
        own: field("Anonymous:") + field("Swap:"),
    }
}

fn count_dir(path: &str) -> usize {
    fs::read_dir(path).map(|d| d.count()).unwrap_or(0)
}

fn children_of(pid: u32) -> Vec<u32> {
    let mut out = Vec::new();
    for task in fs::read_dir(format!("/proc/{pid}/task"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let list = fs::read_to_string(task.path().join("children")).unwrap_or_default();
        out.extend(
            list.split_whitespace()
                .filter_map(|v| v.parse::<u32>().ok()),
        );
    }
    out
}

/// Ask `ready` until it holds or `limit` passes: every few milliseconds at first, and then less
/// and less, as nobody minds a twentieth more of a long wait.
pub fn wait_until(limit: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    loop {
        if ready() {
            return true;
        }
        let waited = started.elapsed();
        if waited > limit {
            return false;
        }
        std::thread::sleep(
            (waited / 20).clamp(Duration::from_millis(4), Duration::from_millis(50)),
        );
    }
}
