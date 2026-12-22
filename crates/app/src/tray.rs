//! The icon in the menu bar or in the system tray, and the window that hides behind it.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::app::App;
use crate::document::visible;
use crate::repo::RepoModel;
use crate::tasks::spawn;
use crate::ui::{Action, MainWindow, Tray, TrayRow};

/// Repositories on the menu: it is for a glance.
const MAX_ROWS: usize = 15;
/// While the app is in the background, repositories that changed are read again this often.
const REFRESH_INTERVAL: Duration = Duration::from_secs(60);

/// The icon and what it shows. It only exists while the user wants it.
pub struct TrayIcon {
    ui: Tray,
    rows: Rc<VecModel<TrayRow>>,
    _refresh: slint::Timer,
}

/// "web-app (main)  ↓1 ↑2 ±6", or `None` if there is nothing to do in it.
fn summary(repo: &RepoModel) -> Option<String> {
    let (head, changes) = (repo.head(), repo.change_count());
    let counts = [("↓", head.behind as usize), ("↑", head.ahead as usize), ("±", changes)];
    let counts: Vec<String> =
        counts.into_iter().filter(|(_, count)| *count > 0).map(|(sign, count)| format!("{sign}{count}")).collect();
    let branch = head.branch.map(|branch| format!(" ({})", visible(&branch))).unwrap_or_default();
    (!counts.is_empty()).then(|| format!("{}{branch}  {}", visible(&repo.name), counts.join(" ")))
}

impl App {
    /// The repositories with something pending.
    pub fn pending(&self) -> Vec<(PathBuf, String)> {
        self.repos.borrow().iter().filter_map(|repo| Some((repo.path.clone(), summary(repo)?))).collect()
    }

    /// Creates or removes the icon, as the preferences say, and updates it.
    pub fn render_tray(self: &Rc<Self>) {
        if !self.settings.borrow().show_menu_bar_extra {
            self.tray.take();
            return;
        }
        if self.tray.borrow().is_none() {
            // Without an icon the app works the same, and closing the window ends it.
            let Ok(ui) = Tray::new() else { return };
            *self.tray.borrow_mut() = Some(self.new_tray(ui));
        }
        let tray = self.tray.borrow();
        let Some(tray) = &*tray else { return };
        let pending = self.pending();
        let text = self.text(|strings| strings.invoke_pending(pending.len() as i32));
        if tray.ui.get_summary() != text {
            tray.ui.set_summary(text);
        }
        let row = |(path, title): (PathBuf, String)| TrayRow {
            id: path.to_string_lossy().as_ref().into(),
            title: SharedString::from(title),
        };
        crate::view::sync(&tray.rows, pending.into_iter().take(MAX_ROWS).map(row).collect());
    }

    fn new_tray(self: &Rc<Self>, ui: Tray) -> TrayIcon {
        let rows: Rc<VecModel<TrayRow>> = Rc::default();
        ui.set_follows_bar(cfg!(target_os = "macos"));
        ui.set_rows(ModelRc::from(rows.clone()));
        let app = self.clone();
        ui.on_open(move |id| {
            app.show_window();
            app.select(Some(PathBuf::from(id.as_str())));
        });
        let app = self.clone();
        ui.on_show_window(move || app.show_window());
        let app = self.clone();
        ui.on_fetch_all(move || app.run(Action::FetchAll));
        let app = self.clone();
        ui.on_quit(move || {
            // It may have to ask.
            if app.is_busy() {
                app.show_window();
            }
            app.quit();
        });
        ui.show().ok();
        let refresh = slint::Timer::default();
        let app = Rc::downgrade(self);
        refresh.start(slint::TimerMode::Repeated, REFRESH_INTERVAL, move || {
            if let Some(app) = app.upgrade().filter(|app| !app.is_active()) {
                app.refresh_stale();
            }
        });
        TrayIcon { ui, rows, _refresh: refresh }
    }

    /// The user closed the window: with the icon the app stays, and without it the app ends.
    pub fn close_window(self: &Rc<Self>) {
        let has_tray = self.tray.borrow().is_some();
        let hidden = has_tray && self.window.upgrade().is_some_and(|window| hide(window.window()));
        if !hidden {
            self.quit();
        }
    }

    pub fn show_window(self: &Rc<Self>) {
        if let Some(window) = self.window.upgrade() {
            show(&window);
        }
    }

    fn refresh_stale(self: &Rc<Self>) {
        let app = self.clone();
        spawn(async move {
            for repo in app.repos.borrow().iter() {
                repo.refresh_if_stale();
            }
        });
    }
}

/// Hides the whole app, as ⌘H: a click on its icon in the Dock brings it back.
#[cfg(target_os = "macos")]
fn hide(_window: &slint::Window) -> bool {
    let Some(thread) = objc2::MainThreadMarker::new() else { return false };
    objc2_app_kit::NSApplication::sharedApplication(thread).hide(None);
    true
}

#[cfg(windows)]
fn hide(window: &slint::Window) -> bool {
    window.with_winit_window(|window| window.set_visible(false)).is_some()
}

/// Some desktops have no tray, and nobody says so: a hidden window could not be recovered.
#[cfg(not(any(target_os = "macos", windows)))]
fn hide(window: &slint::Window) -> bool {
    window.set_minimized(true);
    true
}

pub fn show(window: &MainWindow) {
    let window = window.window();
    #[cfg(target_os = "macos")]
    if let Some(thread) = objc2::MainThreadMarker::new() {
        objc2_app_kit::NSApplication::sharedApplication(thread).unhide(None);
    }
    window.set_minimized(false);
    window.with_winit_window(|window| {
        window.set_visible(true);
        window.focus_window();
    });
}
