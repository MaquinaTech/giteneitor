//! Only one copy runs at a time: opening the app again shows the window of the one that runs, which may be hidden
//! behind its icon. macOS does it by itself.

use std::ptr::null;

use slint::Weak;
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, INFINITE, SetEvent, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows_sys::w;

use crate::tray;
use crate::ui::MainWindow;

/// This is the only copy. It is until the process ends.
pub struct Instance {
    /// Another copy asks for the window.
    show: HANDLE,
}

impl Instance {
    /// `None` if the app was already running: now its window is shown.
    pub fn new() -> Option<Self> {
        // SAFETY: the names are valid, and the handles are open until the process ends. The event goes first: whoever
        // sees the mutex can count on it.
        unsafe {
            let show = CreateEventW(null(), 0, 0, w!("Giteneitor-show"));
            // The installer knows by it that the app is running.
            CreateMutexW(null(), 0, w!("Giteneitor"));
            if GetLastError() == ERROR_ALREADY_EXISTS {
                // Otherwise Windows would not let the other copy come to the front.
                AllowSetForegroundWindow(ASFW_ANY);
                SetEvent(show);
                return None;
            }
            Some(Self { show })
        }
    }

    pub fn listen(self, window: Weak<MainWindow>) {
        // Handles are plain numbers, valid in the whole process.
        let show = self.show as usize;
        std::thread::spawn(move || {
            // SAFETY: the handle is open until the process ends.
            while unsafe { WaitForSingleObject(show as HANDLE, INFINITE) } == WAIT_OBJECT_0 {
                window.upgrade_in_event_loop(|window| tray::show(&window)).ok();
            }
        });
    }
}
