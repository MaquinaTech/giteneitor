//! Starts processes on macOS with `posix_spawn`.
//!
//! `Command` can only start one in a new session by calling `fork`, and a `fork` while another thread uses a system
//! library for the first time leaves the child with that library half initialized: macOS then kills it before it runs
//! ("os_once_t is corrupt").

use std::ffi::{CString, OsStr};
use std::io::{self, ErrorKind};
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus};
use std::ptr;

use super::Streams;

/// From `sys/spawn.h`: the child leads a new session.
const POSIX_SPAWN_SETSID: libc::c_int = 0x0400;

pub struct Child(libc::pid_t);

impl Child {
    pub fn id(&self) -> libc::pid_t {
        self.0
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        let mut status = 0;
        // SAFETY: a child of this process that nobody else waits for.
        while unsafe { libc::waitpid(self.0, &mut status, 0) } == -1 {
            let error = io::Error::last_os_error();
            if error.kind() != ErrorKind::Interrupted {
                return Err(error);
            }
        }
        Ok(ExitStatus::from_raw(status))
    }
}

/// Starts `command` in a new session, with only `streams` open and the default handling of `signals`.
pub fn spawn(command: &Command, streams: &Streams, signals: &[libc::c_int]) -> io::Result<Child> {
    let program = c_string(command.get_program())?;
    let mut arguments = vec![program.clone()];
    for argument in command.get_args() {
        arguments.push(c_string(argument)?);
    }
    let mut environment = Vec::new();
    for (name, value) in command.get_envs() {
        let mut entry = name.to_owned();
        entry.push("=");
        entry.push(value.unwrap_or_default());
        environment.push(c_string(&entry)?);
    }
    let directory = command.get_current_dir().map(|folder| c_string(folder.as_os_str())).transpose()?;
    let (arguments, environment) = (pointers(&arguments), pointers(&environment));
    let (actions, attributes) = (Actions::new()?, Attributes::new()?);
    let mut pid = 0;
    // SAFETY: both structures are initialized, and the strings, the arrays (which end in null) and the descriptors
    // live until the end of the function.
    unsafe {
        let actions = actions.0.as_ptr().cast_mut();
        match &streams.stdin {
            Some(stdin) => check(libc::posix_spawn_file_actions_adddup2(actions, stdin.as_raw_fd(), 0))?,
            None => {
                check(libc::posix_spawn_file_actions_addopen(actions, 0, c"/dev/null".as_ptr(), libc::O_RDONLY, 0))?
            }
        }
        check(libc::posix_spawn_file_actions_adddup2(actions, streams.stdout.as_raw_fd(), 1))?;
        check(libc::posix_spawn_file_actions_adddup2(actions, streams.stderr.as_raw_fd(), 2))?;
        if let Some(directory) = &directory {
            check(libc::posix_spawn_file_actions_addchdir_np(actions, directory.as_ptr()))?;
        }

        let attributes = attributes.0.as_ptr().cast_mut();
        let mut set = MaybeUninit::uninit();
        libc::sigemptyset(set.as_mut_ptr());
        check(libc::posix_spawnattr_setsigmask(attributes, set.as_ptr()))?;
        for signal in signals {
            libc::sigaddset(set.as_mut_ptr(), *signal);
        }
        check(libc::posix_spawnattr_setsigdefault(attributes, set.as_ptr()))?;
        let flags = POSIX_SPAWN_SETSID
            | libc::POSIX_SPAWN_CLOEXEC_DEFAULT
            | libc::POSIX_SPAWN_SETSIGDEF
            | libc::POSIX_SPAWN_SETSIGMASK;
        check(libc::posix_spawnattr_setflags(attributes, flags as libc::c_short))?;

        let (arguments, environment) = (arguments.as_ptr().cast(), environment.as_ptr().cast());
        check(libc::posix_spawn(&mut pid, program.as_ptr(), actions, attributes, arguments, environment))?;
    }
    Ok(Child(pid))
}

struct Actions(MaybeUninit<libc::posix_spawn_file_actions_t>);

impl Actions {
    fn new() -> io::Result<Self> {
        let mut actions = MaybeUninit::uninit();
        // SAFETY: it initializes what it receives.
        check(unsafe { libc::posix_spawn_file_actions_init(actions.as_mut_ptr()) })?;
        Ok(Self(actions))
    }
}

impl Drop for Actions {
    fn drop(&mut self) {
        // SAFETY: initialized in `new`.
        unsafe { libc::posix_spawn_file_actions_destroy(self.0.as_mut_ptr()) };
    }
}

struct Attributes(MaybeUninit<libc::posix_spawnattr_t>);

impl Attributes {
    fn new() -> io::Result<Self> {
        let mut attributes = MaybeUninit::uninit();
        // SAFETY: it initializes what it receives.
        check(unsafe { libc::posix_spawnattr_init(attributes.as_mut_ptr()) })?;
        Ok(Self(attributes))
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: initialized in `new`.
        unsafe { libc::posix_spawnattr_destroy(self.0.as_mut_ptr()) };
    }
}

/// These functions return the error instead of setting `errno`.
fn check(error: libc::c_int) -> io::Result<()> {
    if error == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(error)) }
}

fn c_string(text: &OsStr) -> io::Result<CString> {
    CString::new(text.as_bytes()).map_err(|_| io::Error::new(ErrorKind::InvalidInput, "nul byte in a parameter"))
}

fn pointers(strings: &[CString]) -> Vec<*const libc::c_char> {
    strings.iter().map(|string| string.as_ptr()).chain([ptr::null()]).collect()
}
