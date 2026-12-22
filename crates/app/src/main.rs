// Without this Windows would open a console next to the window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod agents;
mod app;
mod branches;
mod conflict;
#[cfg(target_os = "macos")]
mod dock;
mod document;
mod github;
mod group;
#[cfg(windows)]
mod instance;
mod openers;
mod palette;
mod repo;
mod restore;
mod review;
#[cfg(not(target_os = "macos"))]
mod screen;
mod settings;
mod tasks;
#[cfg(test)]
mod tests;
mod tray;
mod view;
mod worktrees;

/// The interface, generated from `ui/app.slint`.
mod ui {
    slint::include_modules!();
}

use giteneitor_core::{Language, set_language};
use slint::language::ColorScheme;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
use slint::{CloseRequestResponse, ComponentHandle, PlatformError};

use app::App;
use ui::{MainWindow, Theme};

fn main() -> Result<(), PlatformError> {
    // The agents run this same program, without a window.
    let arguments: Vec<String> = std::env::args_os().skip(1).map(|text| text.to_string_lossy().into_owned()).collect();
    match arguments.first().map(String::as_str) {
        Some("agent-hook") => std::process::exit(agents::hook::run(&arguments[1..])),
        Some("mcp") => std::process::exit(agents::mcp::run()),
        _ => {}
    }
    // Diagnostics: GITENEITOR_ROOT=/folder/with/repos (see `App::start`).
    let root = std::env::var("GITENEITOR_ROOT").ok();
    #[cfg(windows)]
    let instance = if root.is_some() {
        None
    } else {
        let Some(instance) = instance::Instance::new() else { return Ok(()) };
        Some(instance)
    };
    // The software renderer uses the least memory and needs no graphics driver. `SLINT_BACKEND` can choose another one.
    if std::env::var_os("SLINT_BACKEND").is_none() {
        slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select()?;
    }
    // Linux desktops find the app's name and icon with it.
    slint::set_xdg_app_id("io.github.maquinatech.giteneitor").ok();
    let window = MainWindow::new()?;
    choose_language();
    window.set_version(env!("CARGO_PKG_VERSION").into());
    let theme = window.global::<Theme>();
    theme.set_code_font(code_font().into());
    // For screenshots: the system's appearance is used otherwise.
    match std::env::var("GITENEITOR_APPEARANCE").as_deref() {
        Ok("dark") => theme.set_scheme(ColorScheme::Dark),
        Ok("light") => theme.set_scheme(ColorScheme::Light),
        _ => {}
    }

    // Diagnostics do not touch what the agents of the user say either.
    let is_real = root.is_none() || std::env::var_os("GITENEITOR_AGENTS").is_some();
    let temporary = || agents::Store::new(std::env::temp_dir().join("giteneitor-agents"));
    let store = if is_real { agents::Store::standard() } else { temporary() };
    let app = App::start(&window, root, store);
    view::connect(&window, &app);
    #[cfg(windows)]
    if let Some(instance) = instance {
        instance.listen(window.as_weak());
    }

    let resized = app.clone();
    window.on_resized(move || resized.update_layout());
    let events = app.clone();
    window.window().on_winit_window_event(move |_, event| {
        match event {
            WindowEvent::Focused(focused) => events.set_active(*focused),
            WindowEvent::Resized(_) => events.update_layout(),
            _ => {}
        }
        EventResult::Propagate
    });
    window.window().on_close_requested(move || {
        app.close_window();
        CloseRequestResponse::KeepWindowShown
    });

    window.show()?;
    #[cfg(not(target_os = "macos"))]
    screen::fit_window(&window);
    #[cfg(target_os = "macos")]
    dock::answer_the_system();
    slint::run_event_loop_until_quit()
}

/// The system's language, or `GITENEITOR_LANGUAGE`.
fn choose_language() {
    let locale = std::env::var("GITENEITOR_LANGUAGE").ok().or_else(sys_locale::get_locale).unwrap_or_default();
    let language = Language::from_locale(&locale);
    set_language(language);
    slint::select_bundled_translation(if language == Language::Spanish { "es" } else { "" }).ok();
}

fn code_font() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(windows) {
        "Consolas"
    } else {
        "monospace"
    }
}
