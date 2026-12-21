use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use crate::{Repository, RunOptions, paths};

/// How long a lookup is trusted when the configuration files did not change (they may `include` others).
const LIFETIME: Duration = Duration::from_secs(600);

struct Entry {
    enabled: bool,
    signature: Vec<Option<SystemTime>>,
    checked: Instant,
}

static ENTRIES: LazyLock<Mutex<HashMap<PathBuf, Entry>>> = LazyLock::new(Mutex::default);

/// The `core.fsmonitor` option passed to every command a `Repository` runs.
///
/// git's builtin file-system monitor is kept when the user's configuration enables it as a boolean: it makes
/// `git status` fast in big repositories. Any other value, notably a hook *command*, is replaced by `false`: the app
/// runs `git status` on its own whenever files change, and a repository's `.git/config` (for example one extracted
/// from a downloaded archive) must never get a command executed that way.
///
/// The value is passed explicitly with `-c`, which overrides every configuration file, so a stale cache entry can
/// only cost speed, never run a command.
pub(crate) fn option(repository: &Repository) -> &'static str {
    if is_builtin_enabled(repository) { "core.fsmonitor=true" } else { "core.fsmonitor=false" }
}

pub(crate) fn is_builtin_enabled(repository: &Repository) -> bool {
    let signature = config_signature(repository);
    let entries = || ENTRIES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(entry) = entries().get(repository.path())
        && entry.signature == signature
        && entry.checked.elapsed() < LIFETIME
    {
        return entry.enabled;
    }
    // `git config` itself never runs the monitor.
    let options = RunOptions { allow_failure: true, cancel: repository.cancel_token().clone(), ..Default::default() };
    let arguments = ["config", "--type=bool", "--get", "core.fsmonitor"];
    // Not remembered if git could not run (e.g. it was cancelled).
    let Ok(output) = repository.runner().run(&arguments, repository.path(), options) else { return false };
    let enabled = output.success() && output.trimmed() == "true";
    entries().insert(repository.path().to_owned(), Entry { enabled, signature, checked: Instant::now() });
    enabled
}

/// Modification dates of the configuration files that usually hold `core.fsmonitor`.
fn config_signature(repository: &Repository) -> Vec<Option<SystemTime>> {
    let environment = repository.runner().environment();
    let folder = |name: &str| environment.get(name).map(PathBuf::from);
    let home = folder("HOME").unwrap_or_else(paths::home);
    let files = [
        Some(folder("GIT_CONFIG_GLOBAL").unwrap_or_else(|| home.join(".gitconfig"))),
        Some(folder("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")).join("git/config")),
        repository.local_common_git_directory().map(|common| common.join("config")),
    ];
    files.into_iter().flatten().map(|file| modified(&file)).collect()
}

fn modified(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).ok()?.modified().ok()
}
