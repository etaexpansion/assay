//! Child processes, each with a time limit, bounded output capture, and its
//! own process group so that everything it starts dies with it.

use std::fmt;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// The most bytes kept from each of a child's output streams, unless its
/// [`Spec`] says otherwise.
pub const CAPTURE_LIMIT: usize = 1 << 20;

/// How often a program whose file is still open for writing is tried again,
/// and how long each try waits. A file written by one thread stays open in
/// a child another thread is starting, until that child runs its program.
pub const BUSY_TRIES: u32 = 100;
const BUSY_PAUSE: Duration = Duration::from_millis(10);

/// The environment variables a child inherits from `assay` itself.
pub const INHERITED: [&str; 13] = [
    "PATH",
    "HOME",
    "TMPDIR",
    "RUSTUP_HOME",
    "CARGO_HOME",
    "RUSTUP_TOOLCHAIN",
    "SDKROOT",
    "DEVELOPER_DIR",
    "LLVM_PROFILE_FILE",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
];

#[cfg(target_os = "macos")]
const PEAK_UNITS_PER_KILOBYTE: u64 = 1024;
#[cfg(not(target_os = "macos"))]
const PEAK_UNITS_PER_KILOBYTE: u64 = 1;

/// How a child process ended.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum Exit {
    /// It exited with this status.
    Code(i32),
    /// It was killed by this signal.
    Signal(i32),
    /// It ran past its time limit and was killed.
    Timeout,
    /// It could not be started.
    Unstarted(String),
}

impl fmt::Display for Exit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Exit::Code(code) => write!(formatter, "{code}"),
            Exit::Signal(signal) => write!(formatter, "signal {signal}"),
            Exit::Timeout => write!(formatter, "timeout"),
            Exit::Unstarted(reason) => write!(formatter, "unstarted {reason}"),
        }
    }
}

impl From<Exit> for String {
    fn from(exit: Exit) -> String {
        exit.to_string()
    }
}

impl TryFrom<String> for Exit {
    type Error = String;

    fn try_from(text: String) -> Result<Exit, String> {
        let number = |digits: &str| {
            digits
                .parse::<i32>()
                .map_err(|_| format!("`{text}` is not an exit status"))
        };
        match text.split_once(' ') {
            None if text == "timeout" => Ok(Exit::Timeout),
            None => number(&text).map(Exit::Code),
            Some(("signal", signal)) => number(signal).map(Exit::Signal),
            Some(("unstarted", reason)) => Ok(Exit::Unstarted(reason.to_string())),
            Some(_) => Err(format!("`{text}` is not an exit status")),
        }
    }
}

/// A child process to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    /// The program, as a path or as a name to find on `PATH`.
    pub program: PathBuf,
    /// Its arguments.
    pub arguments: Vec<String>,
    /// Its whole environment. Nothing else is inherited.
    pub environment: Vec<(String, String)>,
    /// Its working directory.
    pub directory: PathBuf,
    /// How long it may run.
    pub timeout: Duration,
    /// The most bytes kept from each of its output streams.
    pub capture: usize,
}

impl Spec {
    /// A child that runs `program` in `directory` with the inherited
    /// environment and no arguments.
    pub fn new(program: impl Into<PathBuf>, directory: impl Into<PathBuf>) -> Spec {
        Spec {
            program: program.into(),
            arguments: Vec::new(),
            environment: inherited(),
            directory: directory.into(),
            timeout: Duration::from_secs(600),
            capture: CAPTURE_LIMIT,
        }
    }

    /// Adds arguments.
    pub fn arguments<I, S>(mut self, arguments: I) -> Spec
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.arguments.extend(arguments.into_iter().map(Into::into));
        self
    }

    /// Sets one environment variable.
    pub fn variable(mut self, name: &str, value: impl Into<String>) -> Spec {
        self.environment.retain(|(existing, _)| existing != name);
        self.environment.push((name.to_string(), value.into()));
        self
    }

    /// Sets the time limit.
    pub fn timeout(mut self, timeout: Duration) -> Spec {
        self.timeout = timeout;
        self
    }

    /// Sets the most bytes kept from each output stream.
    pub fn capture(mut self, limit: usize) -> Spec {
        self.capture = limit;
        self
    }

    /// The command as a line that can be pasted into a shell.
    pub fn display(&self) -> String {
        let mut words = vec![quote(&self.program.to_string_lossy())];
        words.extend(self.arguments.iter().map(|argument| quote(argument)));
        words.join(" ")
    }
}

/// What a finished child left behind.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// How it ended.
    pub exit: Exit,
    /// Its standard output, up to the capture limit.
    pub stdout: Vec<u8>,
    /// Its standard error, up to the capture limit.
    pub stderr: Vec<u8>,
    /// Wall-clock time from start to exit.
    pub seconds: f64,
    /// Its peak resident memory.
    pub peak_kilobytes: u64,
}

impl Output {
    /// Whether the child exited with status zero.
    pub fn success(&self) -> bool {
        self.exit == Exit::Code(0)
    }
}

/// The variables of this process that children inherit.
pub fn inherited() -> Vec<(String, String)> {
    variables(&INHERITED)
}

/// Those of the named variables that this process has set.
pub fn variables(names: &[&str]) -> Vec<(String, String)> {
    names
        .iter()
        .filter_map(|name| Some((name.to_string(), std::env::var(name).ok()?)))
        .collect()
}

/// Quotes `word` for a POSIX shell when it needs quoting.
pub fn quote(word: &str) -> String {
    let plain =
        |character: char| character.is_ascii_alphanumeric() || "-_=/.,:+@%".contains(character);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// Runs a child to completion or to its time limit.
pub fn run(spec: &Spec) -> Output {
    let started = Instant::now();
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.arguments)
        .env_clear()
        .envs(spec.environment.iter().map(|(name, value)| (name, value)))
        .current_dir(&spec.directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = match unless_busy(|| command.spawn()) {
        Ok(child) => child,
        Err(error) => {
            return Output {
                exit: Exit::Unstarted(error.to_string()),
                stdout: Vec::new(),
                stderr: Vec::new(),
                seconds: 0.0,
                peak_kilobytes: 0,
            };
        }
    };
    let group = child.id() as libc::pid_t;
    let stdout = capture(child.stdout.take().expect("stdout is piped"), spec.capture);
    let stderr = capture(child.stderr.take().expect("stderr is piped"), spec.capture);
    let (exit, usage) = wait(group, started, spec.timeout);
    let seconds = started.elapsed().as_secs_f64();
    unsafe { libc::killpg(group, libc::SIGKILL) };
    Output {
        exit,
        stdout: stdout.join().expect("the stdout reader does not panic"),
        stderr: stderr.join().expect("the stderr reader does not panic"),
        seconds,
        peak_kilobytes: usage.ru_maxrss as u64 / PEAK_UNITS_PER_KILOBYTE,
    }
}

/// What `start` returns, tried again while it fails because the program's
/// file is open for writing, up to [`BUSY_TRIES`] more times.
///
/// # Errors
///
/// Returns the error `start` last failed with.
pub fn unless_busy<T>(mut start: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut tries = 0;
    loop {
        let started = start();
        let busy = matches!(&started, Err(error) if error.raw_os_error() == Some(libc::ETXTBSY));
        if !busy || tries == BUSY_TRIES {
            return started;
        }
        tries += 1;
        std::thread::sleep(BUSY_PAUSE);
    }
}

fn capture(mut stream: impl Read + Send + 'static, limit: usize) -> JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut chunk = [0u8; 8192];
        while let Ok(count @ 1..) = stream.read(&mut chunk) {
            let room = limit - kept.len();
            kept.extend_from_slice(&chunk[..count.min(room)]);
        }
        kept
    })
}

fn wait(group: libc::pid_t, started: Instant, timeout: Duration) -> (Exit, libc::rusage) {
    let mut pause = Duration::from_micros(200);
    loop {
        if let Some(finished) = reap(group, libc::WNOHANG) {
            return finished;
        }
        if started.elapsed() >= timeout {
            unsafe { libc::killpg(group, libc::SIGKILL) };
            let (_, usage) = reap(group, 0).expect("a killed child can be reaped");
            return (Exit::Timeout, usage);
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(5));
    }
}

fn reap(child: libc::pid_t, flags: libc::c_int) -> Option<(Exit, libc::rusage)> {
    let mut status = 0;
    let mut usage = unsafe { std::mem::zeroed::<libc::rusage>() };
    let reaped = unsafe { libc::wait4(child, &mut status, flags, &mut usage) };
    (reaped == child).then(|| {
        let exit = if libc::WIFEXITED(status) {
            Exit::Code(libc::WEXITSTATUS(status))
        } else {
            Exit::Signal(libc::WTERMSIG(status))
        };
        (exit, usage)
    })
}

/// Raises this process's limit on open files as far as the system allows.
pub fn raise_file_limit() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    unsafe {
        libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit);
        limit.rlim_cur = limit.rlim_max.min(10_240);
        libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
    }
}
