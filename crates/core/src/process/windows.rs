use std::io::{self, ErrorKind, PipeReader, PipeWriter, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::{ChildExt, CommandExt};
pub use std::process::Child;
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Console::{
    AttachConsole, CTRL_C_EVENT, FreeConsole, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler,
};
use windows_sys::Win32::System::IO::CancelSynchronousIo;
use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject};
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED, ResumeThread};

use super::Streams;

/// A job object with the child and everything it starts.
pub struct Group {
    job: OwnedHandle,
    pid: u32,
}

impl Group {
    pub fn spawn(mut command: Command, streams: Streams) -> io::Result<(Child, Group)> {
        streams.give_to(&mut command);
        // SAFETY: no attributes and no name; the returned handle is checked and owned.
        let job = unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            OwnedHandle::from_raw_handle(handle)
        };
        // Whether Ctrl+C is ignored is inherited, and some launchers leave it so: `interrupt` needs it to work.
        static ACCEPT_INTERRUPTS: Once = Once::new();
        ACCEPT_INTERRUPTS.call_once(|| {
            // SAFETY: plain system call.
            unsafe { SetConsoleCtrlHandler(None, 0) };
        });
        // `CREATE_NO_WINDOW` gives the child a console of its own that is never shown: no window flashes, and nothing
        // can ask for a password in a terminal. It starts suspended so that it cannot start anything outside the job.
        let mut child = command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED).spawn()?;
        // SAFETY: every handle is open.
        let started = unsafe {
            AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) != 0
                && ResumeThread(child.main_thread_handle().as_raw_handle()) != u32::MAX
        };
        if !started {
            let error = io::Error::last_os_error();
            child.kill().ok();
            child.wait().ok();
            return Err(error);
        }
        let pid = child.id();
        Ok((child, Group { job, pid }))
    }

    /// Sends Ctrl+C to the child's hidden console, which lets git delete its lock files. `false` if that is not
    /// possible: a process can only be attached to one console, so it never works in an app started from a terminal.
    pub fn interrupt(&self) -> bool {
        /// Whether this process is still attached to the console of a previous child.
        static ATTACHED: Mutex<bool> = Mutex::new(false);
        let mut attached = ATTACHED.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: plain system calls; the handler is a static function.
        unsafe {
            if *attached {
                FreeConsole();
                *attached = false;
            }
            if AttachConsole(self.pid) == 0 {
                return false;
            }
            // The event also reaches this process, and without a handler it would end it. (Passing no handler would
            // make Ctrl+C ignored, but every child would inherit that.)
            INTERRUPTED.store(false, Ordering::SeqCst);
            let sent =
                SetConsoleCtrlHandler(Some(ignore_event), 1) != 0 && GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) != 0;
            // Detaching forgets the handler, so it has to wait for the event, which arrives in another thread. If it
            // is late this process stays attached until the next time.
            let limit = Instant::now() + Duration::from_secs(1);
            while sent && !INTERRUPTED.load(Ordering::SeqCst) {
                if Instant::now() >= limit {
                    *attached = true;
                    return true;
                }
                thread::sleep(Duration::from_millis(1));
            }
            FreeConsole();
            sent
        }
    }

    pub fn kill(&self) {
        // SAFETY: the job handle is open.
        unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
    }
}

/// This process received the Ctrl+C that it sent.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn ignore_event(_event: u32) -> windows_sys::core::BOOL {
    INTERRUPTED.store(true, Ordering::SeqCst);
    1
}

pub fn exit_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(-1)
}

/// Reads and writes the child's pipes until they close or `abandon` is called.
pub struct Pipes {
    abandoned: AtomicBool,
}

impl Pipes {
    pub fn new() -> io::Result<Self> {
        Ok(Self { abandoned: AtomicBool::new(false) })
    }

    pub fn abandon(&self, threads: &[JoinHandle<()>]) {
        self.abandoned.store(true, Ordering::SeqCst);
        // A thread may be about to start a blocking call when its I/O is cancelled, so this is repeated until it ends.
        let limit = Instant::now() + Duration::from_secs(1);
        for thread in threads {
            while !thread.is_finished() && Instant::now() < limit {
                // SAFETY: the thread handle is open.
                unsafe { CancelSynchronousIo(thread.as_raw_handle()) };
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// `Ok(0)` at the end of the pipe or once abandoned.
    pub fn read(&self, pipe: &mut PipeReader, buffer: &mut [u8]) -> io::Result<usize> {
        while !self.abandoned.load(Ordering::SeqCst) {
            match pipe.read(buffer) {
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                result => return result,
            }
        }
        Ok(0)
    }

    pub fn write_all(&self, mut pipe: PipeWriter, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() && !self.abandoned.load(Ordering::SeqCst) {
            match pipe.write(data) {
                Ok(count) => data = &data[count..],
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}
