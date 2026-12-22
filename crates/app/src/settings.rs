//! What is kept between launches: the preferences, the window's layout and a cache of the last state.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use giteneitor_core::{Environment, Operation, RepoStatus, persistable};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub const CODE_FONT_SIZE: f32 = 12.0;

/// The preferences: the same file, with the same names, as version 1, a macOS app written in Swift.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub root_folders: Vec<String>,
    pub favorites: Vec<String>,
    pub hidden_repos: Vec<String>,
    /// By repository, the programs of its own configuration that the user allowed. Others ask again.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub allowed_programs: BTreeMap<String, Vec<String>>,
    /// Exact names or patterns (`release/*`).
    pub protected_branches: Vec<String>,
    /// The branch suggested to merge and to create branches from. Empty: the remote's default one.
    pub merge_source_branch: String,
    pub fetch_before_merge: bool,
    /// 0 = off.
    pub auto_fetch_minutes: u32,
    /// An icon in the menu bar or in the system tray.
    pub show_menu_bar_extra: bool,
    /// Asks GitHub once a day for the versions of the app.
    pub check_for_updates: bool,
    /// Asks GitHub's own program (`gh`), if it is installed.
    pub show_pull_requests: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editor_app_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_app_path: Option<String>,
    pub commit_history: Vec<String>,
    pub code_font_size: f32,
    /// Preferences that this version does not use are kept as they were.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            root_folders: Vec::new(),
            favorites: Vec::new(),
            hidden_repos: Vec::new(),
            allowed_programs: BTreeMap::new(),
            protected_branches: vec!["main".into(), "master".into()],
            merge_source_branch: String::new(),
            fetch_before_merge: true,
            auto_fetch_minutes: 0,
            show_menu_bar_extra: false,
            check_for_updates: true,
            show_pull_requests: true,
            editor_app_path: None,
            terminal_app_path: None,
            commit_history: Vec::new(),
            code_font_size: CODE_FONT_SIZE,
            other: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// The saved preferences. On the first launch the usual code folders that exist become the root folders. A file
    /// that cannot be read as preferences is kept aside instead of being overwritten by the next save.
    pub fn load(file: &Path) -> Self {
        match fs::read(file) {
            Ok(data) => serde_json::from_slice(&data).unwrap_or_else(|_| {
                fs::rename(file, file.with_extension("json.unreadable")).ok();
                Self::default()
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let home = std::env::home_dir().unwrap_or_default();
                Self { root_folders: common_code_folders(&home), ..Self::default() }
            }
            Err(_) => {
                fs::rename(file, file.with_extension("json.unreadable")).ok();
                Self::default()
            }
        }
    }

    /// The protected branches as they are typed: separated by commas.
    pub fn protected_text(&self) -> String {
        self.protected_branches.join(", ")
    }

    pub fn set_protected_text(&mut self, text: &str) {
        let names = text.split(',').map(str::trim).filter(|name| !name.is_empty());
        self.protected_branches = names.map(str::to_owned).collect();
    }

    pub fn is_protected(&self, branch: &str) -> bool {
        self.protected_branches.iter().any(|pattern| matches_pattern(pattern, branch))
    }

    pub fn remember_message(&mut self, message: &str) {
        let message = message.trim();
        if message.is_empty() {
            return;
        }
        self.commit_history.retain(|other| other != message);
        self.commit_history.insert(0, message.to_owned());
        self.commit_history.truncate(30);
    }
}

/// First-launch guess at where repositories live. Folders that macOS protects with a privacy prompt (Documents,
/// Desktop, Downloads) are never probed.
pub fn common_code_folders(home: &Path) -> Vec<String> {
    let names = ["Developer", "Projects", "Code", "Repos", "source/repos", "src", "dev", "Sites", "GitHub"];
    let mut seen = HashSet::new();
    names
        .into_iter()
        .map(|name| home.join(name))
        .filter(|folder| folder.is_dir())
        // The same folder under two names (a link, or `dev` and `Dev`) is listed once.
        .filter(|folder| seen.insert(fs::canonicalize(folder).unwrap_or_else(|_| folder.clone())))
        .map(|folder| folder.to_string_lossy().into_owned())
        .collect()
}

/// Shell-style patterns: `*` is any text, slashes included, and `?` any character.
pub fn matches_pattern(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut at, mut read) = (0, 0);
    // Where to go back to when the text after a `*` does not match: the star, and how much it took.
    let mut star: Option<(usize, usize)> = None;
    while read < text.len() {
        match pattern.get(at) {
            Some('*') => {
                star = Some((at, read));
                at += 1;
            }
            Some(&expected) if expected == '?' || expected == text[read] => {
                at += 1;
                read += 1;
            }
            _ => match star {
                Some((position, taken)) => {
                    star = Some((position, taken + 1));
                    at = position + 1;
                    read = taken + 1;
                }
                None => return false,
            },
        }
    }
    pattern[at..].iter().all(|&character| character == '*')
}

/// The window's layout and the last selection.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Layout {
    pub selected: Option<PathBuf>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub sidebar_width: Option<f32>,
    pub column_width: Option<f32>,
}

/// What the app last saw before quitting, to draw the window complete at once and refresh it afterwards. If it is
/// missing or damaged the app starts as on its first launch.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cache {
    pub roots: Vec<String>,
    pub hidden: Vec<String>,
    pub repos: Vec<CachedRepo>,
    /// The part of the login shell's environment that is safe to store.
    pub environment: BTreeMap<String, String>,
    /// The agents' sessions that ended while the user was looking, and when.
    pub seen_sessions: HashMap<String, u64>,
    /// When the versions of the app were last asked for (milliseconds since 1970), and the newest one.
    pub versions_asked: u64,
    pub newest_version: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CachedRepo {
    pub path: PathBuf,
    pub group: Option<String>,
    #[serde(default)]
    pub main: Option<PathBuf>,
    pub status: Option<RepoStatus>,
    pub operation: Option<Operation>,
}

impl Cache {
    /// Larger statuses (a huge untracked tree) are not stored: they would make the file big and slow to read.
    pub const MAX_CHANGES: usize = 1_000;

    pub fn environment(&self) -> Option<Environment> {
        // Only the storable part is ever used, whatever the file holds.
        let environment = persistable(&self.environment.iter().collect());
        (!environment.is_empty()).then_some(environment)
    }

    pub fn set_environment(&mut self, environment: &Environment) {
        self.environment = persistable(environment)
            .iter()
            .filter_map(|(name, value)| Some((name.to_owned(), value.to_str()?.to_owned())))
            .collect();
    }
}

/// Where everything is stored.
#[derive(Clone, Debug)]
pub struct Storage {
    pub settings: PathBuf,
    pub layout: PathBuf,
    pub cache: PathBuf,
}

impl Storage {
    /// The system's folders for an app's preferences and caches.
    pub fn standard() -> Self {
        let home = std::env::home_dir().unwrap_or_default();
        let folder = |variable: &str, default: &str| {
            let set = std::env::var_os(variable).map(PathBuf::from).filter(|path| path.is_absolute());
            set.unwrap_or_else(|| home.join(default))
        };
        let (config, cache) = if cfg!(target_os = "macos") {
            (home.join("Library/Application Support/Giteneitor"), home.join("Library/Caches/Giteneitor"))
        } else if cfg!(windows) {
            let local = folder("LOCALAPPDATA", r"AppData\Local").join("Giteneitor");
            (folder("APPDATA", r"AppData\Roaming").join("Giteneitor"), local)
        } else {
            (
                folder("XDG_CONFIG_HOME", ".config").join("giteneitor"),
                folder("XDG_CACHE_HOME", ".cache").join("giteneitor"),
            )
        };
        Self {
            settings: config.join("settings.json"),
            layout: config.join("window.json"),
            cache: cache.join("repositories.json"),
        }
    }
}

/// A path as it is shown: `~` is the home folder, except on Windows, where it is not used.
pub fn shown_path(path: &str) -> String {
    let home = std::env::home_dir().filter(|home| !cfg!(windows) && home.parent().is_some());
    match home.as_ref().and_then(|home| Path::new(path).strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.to_owned(),
    }
}

pub fn read<T: DeserializeOwned + Default>(file: &Path) -> T {
    fs::read(file).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
}

/// Writes the whole file or nothing: an interrupted write never leaves half a file.
pub fn write(file: &Path, value: &impl Serialize) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    // Several processes may write the same one.
    let temporary = file.with_extension(format!("json.{}.new", std::process::id()));
    fs::write(&temporary, serde_json::to_vec_pretty(value)?)?;
    fs::rename(temporary, file)
}
