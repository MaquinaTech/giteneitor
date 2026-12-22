use std::io::{self, ErrorKind, PipeReader, PipeWriter, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::process::ExitStatusExt;
#[cfg(not(target_os = "macos"))]
pub use std::process::Child;
use std::process::{Command, ExitStatus};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;

use super::Streams;
#[cfg(target_os = "macos")]
pub use super::macos::Child;

/// The child's session and process group, which its descendants belong to unless they detach themselves.
pub struct Group(libc::pid_t);

/// They get their default handling whatever the app inherited (`nohup`, a debugger…).
const SIGNALS: [libc::c_int; 12] = [
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGHUP,
    libc::SIGPIPE,
    libc::SIGCHLD,
    libc::SIGALRM,
    libc::SIGUSR1,
    libc::SIGUSR2,
    libc::SIGTSTP,
    libc::SIGTTIN,
    libc::SIGTTOU,
];

impl Group {
    #[cfg(target_os = "macos")]
    pub fn spawn(command: Command, streams: Streams) -> io::Result<(Child, Group)> {
        let child = super::macos::spawn(&command, &streams, &SIGNALS)?;
        let group = Group(child.id());
        Ok((child, group))
    }

    #[cfg(not(target_os = "macos"))]
    pub fn spawn(mut command: Command, streams: Streams) -> io::Result<(Child, Group)> {
        use std::os::unix::process::CommandExt;

        streams.give_to(&mut command);
        // SAFETY: the closure only calls async-signal-safe functions.
        unsafe {
            command.pre_exec(|| {
                // New session: no controlling terminal, own process group.
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                for signal in SIGNALS {
                    libc::signal(signal, libc::SIG_DFL);
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        let group = Group(child.id() as libc::pid_t);
        Ok((child, group))
    }

    /// Asks the group to end, giving git the chance to delete its lock files. `false` if that is not possible.
    pub fn interrupt(&self) -> bool {
        self.signal(libc::SIGTERM);
        true
    }

    pub fn kill(&self) {
        self.signal(libc::SIGKILL);
    }

    fn signal(&self, signal: libc::c_int) {
        // SAFETY: plain system call; a group that no longer exists is only an error result.
        unsafe { libc::kill(-self.0, signal) };
    }
}

pub fn exit_code(status: ExitStatus) -> i32 {
    status.code().or_else(|| status.signal().map(|signal| 128 + signal)).unwrap_or(-1)
}

/// Reads and writes the child's pipes until they close or `abandon` is called: closing the write end of an
/// internal pipe wakes up every thread that waits in `poll`.
pub struct Pipes {
    abandoned: PipeReader,
    trigger: Mutex<Option<PipeWriter>>,
}

impl Pipes {
    pub fn new() -> io::Result<Self> {
        let (abandoned, trigger) = io::pipe()?;
        Ok(Self { abandoned, trigger: Mutex::new(Some(trigger)) })
    }

    pub fn abandon(&self, _threads: &[JoinHandle<()>]) {
        self.trigger.lock().unwrap_or_else(PoisonError::into_inner).take();
    }

    /// `Ok(0)` at the end of the pipe or once abandoned.
    pub fn read(&self, pipe: &mut PipeReader, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            if !self.ready(pipe.as_fd(), libc::POLLIN)? {
                return Ok(0);
            }
            match pipe.read(buffer) {
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                result => return result,
            }
        }
    }

    pub fn write_all(&self, mut pipe: PipeWriter, mut data: &[u8]) -> io::Result<()> {
        let fd = pipe.as_raw_fd();
        // SAFETY: `fd` is open for as long as `pipe` lives. Only this end becomes non-blocking.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        while !data.is_empty() && self.ready(pipe.as_fd(), libc::POLLOUT)? {
            match pipe.write(data) {
                Ok(count) => data = &data[count..],
                Err(error) if matches!(error.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Waits until `fd` can be used; `false` once abandoned.
    fn ready(&self, fd: BorrowedFd, events: libc::c_short) -> io::Result<bool> {
        let entry = |fd: libc::c_int, events| libc::pollfd { fd, events, revents: 0 };
        let mut entries = [entry(self.abandoned.as_raw_fd(), libc::POLLIN), entry(fd.as_raw_fd(), events)];
        loop {
            // SAFETY: `entries` is a valid array of its length and both descriptors are open.
            if unsafe { libc::poll(entries.as_mut_ptr(), entries.len() as libc::nfds_t, -1) } >= 0 {
                return Ok(entries[0].revents == 0);
            }
            let error = io::Error::last_os_error();
            if error.kind() != ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}
