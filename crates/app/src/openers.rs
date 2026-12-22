//! Opens folders, files and web pages in other apps.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::settings::Settings;

/// An app that can be opened: how the user knows it, and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub name: String,
    path: PathBuf,
}

impl App {
    fn new(path: PathBuf) -> Self {
        let name = path.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        Self { name, path }
    }

    #[cfg(not(target_os = "macos"))]
    fn named(name: &str, path: PathBuf) -> Self {
        Self { name: name.to_owned(), path }
    }
}

/// The editor chosen in the preferences, or the first known one that is installed.
pub fn editor(settings: &Settings) -> Option<App> {
    settings.editor_app_path.as_ref().map(|path| App::new(path.into())).or_else(system::editor)
}

pub fn terminal(settings: &Settings) -> Option<App> {
    settings.terminal_app_path.as_ref().map(|path| App::new(path.into())).or_else(system::terminal)
}

/// Without a known editor, one that comes with the system opens the file. Never the app that the system chooses for it:
/// that would run a script or a program. A folder is only shown.
pub fn open_in_editor(app: Option<&App>, path: &Path) -> io::Result<()> {
    match app {
        Some(app) => system::open_with(app, path),
        None if path.is_dir() => system::reveal(path),
        None => system::open_text(path),
    }
}

/// The system has an editor of its own.
pub const HAS_TEXT_EDITOR: bool = cfg!(any(target_os = "macos", windows));

pub fn open_in_terminal(app: Option<&App>, folder: &Path) -> io::Result<()> {
    let app = app.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    system::open_terminal(app, folder)
}

/// Shows a file or folder in Finder, Explorer or the desktop's file manager.
pub fn show_in_files(path: &Path) -> io::Result<()> {
    system::reveal(path)
}

/// Opens an `https` address in the browser. Anything else is refused: the address comes from a repository's
/// configuration.
pub fn open_web(address: &str) -> io::Result<()> {
    if address.starts_with("https://") || address.starts_with("http://") {
        system::open(Path::new(address))
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

/// Starts a program and forgets it.
fn start(command: &mut Command) -> io::Result<()> {
    let mut child = command.spawn()?;
    // Waited for, so that it does not remain as a zombie when it ends.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(target_os = "macos")]
mod system {
    use super::*;

    const EDITORS: [&str; 10] = [
        "Visual Studio Code",
        "Cursor",
        "Zed",
        "Windsurf",
        "VSCodium",
        "Visual Studio Code - Insiders",
        "Sublime Text",
        "Nova",
        "BBEdit",
        "Xcode",
    ];

    pub fn editor() -> Option<App> {
        let folders = [PathBuf::from("/Applications"), std::env::home_dir()?.join("Applications")];
        let paths =
            EDITORS.iter().flat_map(|name| folders.iter().map(move |folder| folder.join(format!("{name}.app"))));
        paths.into_iter().find(|path| path.exists()).map(App::new)
    }

    pub fn terminal() -> Option<App> {
        Some(App::new("/System/Applications/Utilities/Terminal.app".into()))
    }

    pub fn open(target: &Path) -> io::Result<()> {
        start(Command::new("/usr/bin/open").arg(target))
    }

    pub fn open_text(file: &Path) -> io::Result<()> {
        start(Command::new("/usr/bin/open").arg("-t").arg(file))
    }

    pub fn open_with(app: &App, path: &Path) -> io::Result<()> {
        start(Command::new("/usr/bin/open").arg("-a").arg(&app.path).arg(path))
    }

    pub fn open_terminal(app: &App, folder: &Path) -> io::Result<()> {
        open_with(app, folder)
    }

    pub fn reveal(path: &Path) -> io::Result<()> {
        start(Command::new("/usr/bin/open").arg("-R").arg(path))
    }
}

#[cfg(windows)]
mod system {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;

    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    const CREATE_NEW_CONSOLE: u32 = 0x10;

    pub fn editor() -> Option<App> {
        let base = |variable: &str| std::env::var_os(variable).map(PathBuf::from);
        let local = base("LOCALAPPDATA").map(|folder| folder.join("Programs"));
        let editors = [
            ("Visual Studio Code", r"Microsoft VS Code\Code.exe"),
            ("Cursor", r"cursor\Cursor.exe"),
            ("Zed", r"Zed\Zed.exe"),
            ("Windsurf", r"Windsurf\Windsurf.exe"),
            ("VSCodium", r"VSCodium\VSCodium.exe"),
            ("Sublime Text", r"Sublime Text\sublime_text.exe"),
            ("Notepad++", r"Notepad++\notepad++.exe"),
        ];
        let folders: Vec<PathBuf> = [local, base("ProgramFiles")].into_iter().flatten().collect();
        editors.iter().find_map(|(name, file)| {
            let path = folders.iter().map(|folder| folder.join(file)).find(|path| path.exists())?;
            Some(App::named(name, path))
        })
    }

    pub fn terminal() -> Option<App> {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        // An alias that Windows creates for the store app; `exists` cannot follow it.
        let windows_terminal = local.map(|folder| folder.join(r"Microsoft\WindowsApps\wt.exe"));
        if let Some(path) = windows_terminal.filter(|path| std::fs::symlink_metadata(path).is_ok()) {
            return Some(App::named("Windows Terminal", path));
        }
        let system = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32");
        Some(App::named("PowerShell", system.join(r"WindowsPowerShell\v1.0\powershell.exe")))
    }

    pub fn open(target: &Path) -> io::Result<()> {
        let wide = |text: &OsStr| -> Vec<u16> { text.encode_wide().chain([0]).collect() };
        let (verb, target) = (wide(OsStr::new("open")), wide(target.as_os_str()));
        // SAFETY: both strings end in NUL and outlive the call.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // Documented as "greater than 32 if it succeeds".
        if result as isize > 32 { Ok(()) } else { Err(io::Error::last_os_error()) }
    }

    pub fn open_text(file: &Path) -> io::Result<()> {
        let system = std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?;
        start(Command::new(PathBuf::from(system).join(r"System32\notepad.exe")).arg(file))
    }

    pub fn open_with(app: &App, path: &Path) -> io::Result<()> {
        start(Command::new(&app.path).arg(path))
    }

    pub fn open_terminal(app: &App, folder: &Path) -> io::Result<()> {
        let mut command = Command::new(&app.path);
        if app.path.file_name().is_some_and(|name| name == "wt.exe") {
            // Its own folder by its short name: a `;` in the full one would start another command.
            command.args(["-d", "."]);
        }
        start(command.current_dir(folder).creation_flags(CREATE_NEW_CONSOLE))
    }

    pub fn reveal(path: &Path) -> io::Result<()> {
        // Explorer wants this exact syntax, quotes included. A Windows path cannot contain quotes.
        let argument = format!("/select,\"{}\"", path.display());
        start(Command::new("explorer.exe").raw_arg(argument))
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use super::*;

    fn find(program: &str) -> Option<PathBuf> {
        let folders = std::env::var_os("PATH")?;
        std::env::split_paths(&folders)
            .filter(|folder| folder.is_absolute())
            .map(|folder| folder.join(program))
            .find(|path| path.is_file())
    }

    pub fn editor() -> Option<App> {
        let editors = [
            ("Visual Studio Code", "code"),
            ("Cursor", "cursor"),
            ("Zed", "zed"),
            ("Zed", "zeditor"),
            ("Windsurf", "windsurf"),
            ("VSCodium", "codium"),
            ("Sublime Text", "subl"),
            ("Kate", "kate"),
            ("GNOME Text Editor", "gnome-text-editor"),
        ];
        editors.iter().find_map(|(name, program)| Some(App::named(name, find(program)?)))
    }

    pub fn terminal() -> Option<App> {
        let terminals = [
            ("Ptyxis", "ptyxis"),
            ("GNOME Terminal", "gnome-terminal"),
            ("Konsole", "konsole"),
            ("Ghostty", "ghostty"),
            ("Kitty", "kitty"),
            ("Alacritty", "alacritty"),
            ("Foot", "foot"),
            ("Xfce Terminal", "xfce4-terminal"),
            ("XTerm", "xterm"),
        ];
        let chosen = std::env::var("TERMINAL").ok().and_then(|program| find(&program)).map(App::new);
        chosen.or_else(|| terminals.iter().find_map(|(name, program)| Some(App::named(name, find(program)?))))
    }

    pub fn open(target: &Path) -> io::Result<()> {
        start(Command::new("xdg-open").arg(target))
    }

    /// There is no common one.
    pub fn open_text(_: &Path) -> io::Result<()> {
        Err(io::ErrorKind::NotFound.into())
    }

    pub fn open_with(app: &App, path: &Path) -> io::Result<()> {
        start(Command::new(&app.path).arg(path))
    }

    pub fn open_terminal(app: &App, folder: &Path) -> io::Result<()> {
        let mut command = Command::new(&app.path);
        // These run in a process that is already open, which does not see the folder of the command.
        match app.path.file_name().and_then(|name| name.to_str()) {
            Some("gnome-terminal") => drop(command.arg(format!("--working-directory={}", folder.display()))),
            Some("ptyxis") => drop(command.args(["--new-window", "-d"]).arg(folder)),
            Some("konsole") => drop(command.arg("--workdir").arg(folder)),
            _ => {}
        }
        start(command.current_dir(folder))
    }

    /// There is no common way to select a file: its folder is opened.
    pub fn reveal(path: &Path) -> io::Result<()> {
        open(if path.is_dir() { path } else { path.parent().unwrap_or(path) })
    }
}
