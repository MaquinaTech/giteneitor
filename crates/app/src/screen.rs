//! The first place of the window. Windows opens it with the size it asks for, even if it does not fit on the screen.

use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::dpi::{PhysicalPosition, PhysicalSize};

use crate::tasks::spawn;
use crate::ui::MainWindow;

/// The taskbar is over the screen, usually at the bottom.
const TASKBAR: f64 = 48.0;

/// Where something of `length` goes if it does not fit where it is: as it was, or centered, and never larger than the
/// screen.
fn fit(position: i32, length: u32, start: i32, available: u32) -> (i32, u32) {
    if position >= start && position + length as i32 <= start + available as i32 {
        return (position, length);
    }
    let length = length.min(available);
    (start + (available - length) as i32 / 2, length)
}

/// Moves the window, and makes it smaller if it has to, so that all of it is seen. Where the system decides the place of
/// the windows (Wayland) it is left as it is.
pub fn fit_window(window: &MainWindow) {
    let window = window.clone_strong();
    // It does not exist until the events run.
    spawn(async move {
        let Ok(window) = window.window().winit_window().await else { return };
        let (Some(monitor), Ok(position)) = (window.current_monitor(), window.outer_position()) else { return };
        let (start, screen) = (monitor.position(), monitor.size());
        let (outer, inner) = (window.outer_size(), window.inner_size());
        let taskbar = (TASKBAR * monitor.scale_factor()) as u32;
        let (x, width) = fit(position.x, outer.width, start.x, screen.width);
        let (y, height) = fit(position.y, outer.height, start.y, screen.height.saturating_sub(taskbar));
        if (width, height) != (outer.width, outer.height) {
            // The rest is the window's frame.
            let size = PhysicalSize::new(
                width.saturating_sub(outer.width - inner.width),
                height.saturating_sub(outer.height - inner.height),
            );
            let _ = window.request_inner_size(size);
        }
        if (x, y) != (position.x, position.y) {
            window.set_outer_position(PhysicalPosition::new(x, y));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::fit;

    #[test]
    fn windows_fit_on_the_screen() {
        assert_eq!(fit(138, 1240, 0, 1920), (138, 1240), "it fits where it is");
        assert_eq!(fit(200, 800, 0, 900), (50, 800), "it is moved");
        assert_eq!(fit(130, 800, 0, 720), (0, 720), "it is made smaller");
        assert_eq!(fit(-1300, 1240, -1366, 1366), (-1300, 1240), "a screen on the left");
        assert_eq!(fit(-300, 1240, -1366, 1366), (-1303, 1240), "it would be on two screens");
    }
}
