//! Runs a subprocess that can always be stopped.
//!
//! - The child is cut off from any terminal, so tools like `ssh` can never wait for a password there, and it leads
//!   its own process group (Unix) or job object (Windows).
//! - Stopping (cancellation, timeout, output limit) reaches the whole group, so hooks and other descendants die with
//!   git. The first signal lets git delete its lock files; after `KILL_GRACE` the group is killed.
//! - Once the direct child has exited, the call returns at most `DRAIN_GRACE` later even if a descendant still holds
//!   the pipes open (e.g. a hook that started a background job).

use std::collections::HashMap;
use std::io::{self, PipeReader, PipeWriter};
use std::path::Path;
use std::process::Command;
#[cfg(not(target_os = "macos"))]
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::Environment;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(unix)]
#[path = "unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

use platform::{Child, Group, Pipes};

/// The child's ends of its pipes. Without a `stdin` it reads nothing.
struct Streams {
    stdin: Option<PipeReader>,
    stdout: PipeWriter,
    stderr: PipeWriter,
}

#[cfg(not(target_os = "macos"))]
impl Streams {
    fn give_to(self, command: &mut Command) {
        command.stdin(self.stdin.map_or_else(Stdio::null, Stdio::from)).stdout(self.stdout).stderr(self.stderr);
    }
}

pub(crate) const KILL_GRACE: Duration = Duration::from_secs(2);
pub(crate) const DRAIN_GRACE: Duration = Duration::from_secs(2);

/// Stops, from any thread, the commands that run with it. Once cancelled it stays cancelled.
#[derive(Clone, Default)]
pub struct CancelToken(Arc<TokenState>);

#[derive(Default)]
struct TokenState {
    cancelled: AtomicBool,
    listeners: Mutex<(u64, HashMap<u64, Sender<Event>>)>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        let listeners = self.0.listeners.lock().unwrap_or_else(PoisonError::into_inner);
        for listener in listeners.1.values() {
            listener.send(Event::Cancelled).ok();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }

    fn subscribe(&self, sender: Sender<Event>) -> Subscription<'_> {
        let mut listeners = self.0.listeners.lock().unwrap_or_else(PoisonError::into_inner);
        listeners.0 += 1;
        let id = listeners.0;
        // `cancel` may have run just before: then nobody else will send the event.
        if self.is_cancelled() {
            sender.send(Event::Cancelled).ok();
        }
        listeners.1.insert(id, sender);
        Subscription { token: self, id }
    }
}

struct Subscription<'a> {
    token: &'a CancelToken,
    id: u64,
}

impl Drop for Subscription<'_> {
    fn drop(&mut self) {
        self.token.0.listeners.lock().unwrap_or_else(PoisonError::into_inner).1.remove(&self.id);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    TimedOut,
    Cancelled,
    Launch(String),
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Limits {
    /// Maximum total run time.
    pub timeout: Option<Duration>,
    /// Maximum time without any output on stdout or stderr.
    pub idle_timeout: Option<Duration>,
    /// Stop reading (and stop the process) once stdout exceeds this many bytes.
    pub max_output_bytes: Option<usize>,
}

#[derive(Debug)]
pub(crate) struct Output {
    /// A process ended by signal `n` reports `128 + n`, like shells do.
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// `stdout` was cut at `Limits::max_output_bytes` and the process was stopped.
    pub truncated: bool,
}

pub(crate) struct ChildProcess<'a> {
    pub executable: &'a Path,
    pub arguments: &'a [&'a str],
    pub directory: &'a Path,
    pub environment: &'a Environment,
    pub input: Option<Vec<u8>>,
}

enum Event {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    /// One of the output pipes was closed or abandoned.
    Closed,
    Exited(i32),
    Cancelled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Cancelled,
    TimedOut,
    OutputLimit,
}

impl ChildProcess<'_> {
    pub fn run(self, limits: Limits, cancel: &CancelToken) -> Result<Output, Failure> {
        if cancel.is_cancelled() {
            return Err(Failure::Cancelled);
        }
        if !self.directory.is_dir() {
            return Err(Failure::Launch(format!("No such directory: {}", self.directory.display())));
        }
        let launch = |error: io::Error| Failure::Launch(format!("{}: {error}", self.executable.display()));

        let pipes = Arc::new(Pipes::new().map_err(launch)?);
        // Not the pipes that `Command` makes: on Windows those cannot be abandoned.
        let (stdout, child_stdout) = io::pipe().map_err(launch)?;
        let (stderr, child_stderr) = io::pipe().map_err(launch)?;
        let (child_stdin, input) = match self.input {
            Some(data) => {
                let (child_stdin, stdin) = io::pipe().map_err(launch)?;
                (Some(child_stdin), Some((stdin, data)))
            }
            None => (None, None),
        };
        let mut command = Command::new(self.executable);
        command.args(self.arguments).current_dir(self.directory).env_clear().envs(self.environment.iter());
        // Its ends of the pipes are not kept here: they would never be seen to close.
        let streams = Streams { stdin: child_stdin, stdout: child_stdout, stderr: child_stderr };
        let (child, group) = Group::spawn(command, streams).map_err(launch)?;

        let (sender, events) = mpsc::channel();
        let mut threads = vec![
            read(stdout, pipes.clone(), sender.clone(), Event::Stdout),
            read(stderr, pipes.clone(), sender.clone(), Event::Stderr),
        ];
        let open_pipes = threads.len();
        if let Some((stdin, data)) = input {
            let pipes = pipes.clone();
            // The child may exit without reading everything; that is not an error.
            threads.push(spawn_thread("git-stdin", move || drop(pipes.write_all(stdin, &data))));
        }
        wait(child, sender.clone());
        let _subscription = cancel.subscribe(sender);

        let started = Instant::now();
        let mut run = Run {
            limits,
            group,
            pipes,
            threads,
            open_pipes,
            started,
            last_activity: started,
            stop: None,
            exit_code: None,
            kill_at: None,
            abandon_at: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        while run.exit_code.is_none() || run.open_pipes > 0 {
            run.check_deadlines(Instant::now());
            let event = match run.next_deadline() {
                Some(deadline) => events.recv_timeout(deadline.saturating_duration_since(Instant::now())),
                None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match event {
                Ok(event) => run.handle(event),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        // Unblocks the writer if a descendant keeps stdin open without reading it.
        run.pipes.abandon(&run.threads);
        match run.stop {
            Some(Stop::TimedOut) => Err(Failure::TimedOut),
            Some(Stop::Cancelled) => Err(Failure::Cancelled),
            Some(Stop::OutputLimit) | None => Ok(Output {
                exit_code: run.exit_code.unwrap_or(-1),
                stdout: run.stdout,
                stderr: run.stderr,
                truncated: run.stop.is_some(),
            }),
        }
    }
}

/// The state of one execution, driven by the events of its threads.
struct Run {
    limits: Limits,
    group: Group,
    pipes: Arc<Pipes>,
    threads: Vec<JoinHandle<()>>,
    open_pipes: usize,
    started: Instant,
    last_activity: Instant,
    stop: Option<Stop>,
    exit_code: Option<i32>,
    /// When the group is killed because it ignored the first signal.
    kill_at: Option<Instant>,
    /// When the pipes are no longer waited for.
    abandon_at: Option<Instant>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Run {
    fn handle(&mut self, event: Event) {
        match event {
            Event::Stdout(data) => {
                self.last_activity = Instant::now();
                // Past the limit the rest of stdout is discarded while the process stops.
                if self.stop != Some(Stop::OutputLimit) {
                    self.stdout.extend_from_slice(&data);
                    if let Some(limit) = self.limits.max_output_bytes
                        && self.stdout.len() > limit
                    {
                        self.stdout.truncate(limit);
                        self.begin_stop(Stop::OutputLimit);
                    }
                }
            }
            Event::Stderr(data) => {
                self.last_activity = Instant::now();
                self.stderr.extend_from_slice(&data);
            }
            Event::Closed => self.open_pipes -= 1,
            Event::Exited(code) => {
                if self.exit_code.is_none() {
                    self.exit_code = Some(code);
                    // A descendant may keep the pipes open long after the child exited: stop waiting for it.
                    self.abandon_at = Some(Instant::now() + DRAIN_GRACE);
                }
            }
            Event::Cancelled => self.begin_stop(Stop::Cancelled),
        }
    }

    fn begin_stop(&mut self, reason: Stop) {
        if self.stop.is_some() {
            return;
        }
        self.stop = Some(reason);
        let grace = if self.group.interrupt() { KILL_GRACE } else { Duration::ZERO };
        self.kill_at = Some(Instant::now() + grace);
    }

    fn check_deadlines(&mut self, now: Instant) {
        // Once the child has exited only the drain grace applies.
        if self.stop.is_none() && self.exit_code.is_none() && self.timeout_at().is_some_and(|at| now >= at) {
            self.begin_stop(Stop::TimedOut);
        }
        if self.kill_at.is_some_and(|at| now >= at) {
            self.kill_at = None;
            self.group.kill();
            let limit = now + DRAIN_GRACE;
            self.abandon_at = Some(self.abandon_at.map_or(limit, |at| at.min(limit)));
        }
        if self.abandon_at.is_some_and(|at| now >= at) {
            self.abandon_at = None;
            self.pipes.abandon(&self.threads);
            // A process stuck in the kernel cannot even be killed: leave it behind.
            self.exit_code.get_or_insert(-1);
        }
    }

    fn timeout_at(&self) -> Option<Instant> {
        let total = self.limits.timeout.map(|timeout| self.started + timeout);
        let idle = self.limits.idle_timeout.map(|timeout| self.last_activity + timeout);
        [total, idle].into_iter().flatten().min()
    }

    fn next_deadline(&self) -> Option<Instant> {
        let timeout = if self.stop.is_none() && self.exit_code.is_none() { self.timeout_at() } else { None };
        [timeout, self.kill_at, self.abandon_at].into_iter().flatten().min()
    }
}

/// These threads only move bytes, so a small stack is enough.
fn spawn_thread(name: &str, body: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    thread::Builder::new()
        .name(name.to_owned())
        .stack_size(128 * 1024)
        .spawn(body)
        .expect("the system refused to create a thread")
}

fn read(mut pipe: PipeReader, pipes: Arc<Pipes>, sender: Sender<Event>, event: fn(Vec<u8>) -> Event) -> JoinHandle<()> {
    spawn_thread("git-output", move || {
        let mut buffer = vec![0; 64 * 1024];
        while let Ok(count @ 1..) = pipes.read(&mut pipe, &mut buffer) {
            if sender.send(event(buffer[..count].to_vec())).is_err() {
                return;
            }
        }
        sender.send(Event::Closed).ok();
    })
}

fn wait(mut child: Child, sender: Sender<Event>) {
    spawn_thread("git-wait", move || {
        let code = child.wait().map_or(-1, platform::exit_code);
        sender.send(Event::Exited(code)).ok();
    });
}
