//! What a repository's own configuration may run while the app only reads it.
//!
//! The app runs `git status` by itself, on every repository it finds and whenever files change. The configuration of a
//! folder that did not come from `git clone` (a downloaded archive, a shared folder) can name programs that git runs
//! in the meantime, so nothing of it is run without the user's permission.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use crate::{GitError, Repository, RunOptions, paths};

/// How long a lookup is trusted when the configuration files did not change (they may `include` others).
const LIFETIME: Duration = Duration::from_secs(600);

const TIMEOUT: Duration = Duration::from_secs(60);

/// How deep submodules inside submodules are looked at. Deeper ones ask for permission.
const MAX_SUBMODULE_DEPTH: usize = 5;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Policy {
    /// git's builtin file-system monitor.
    fsmonitor: bool,
    /// The filters that the repository itself defines, as `filter.name.clean = command`, and its hooks that would run
    /// when the app uses an index or a reference of its own.
    programs: Vec<String>,
    /// It has registered submodules.
    submodules: bool,
    /// Its configuration includes other files, whose changes are not noticed.
    includes: bool,
    /// It was cloned without all its contents.
    partial: bool,
    /// Where its files are, if `core.worktree` says that it is not where its `.git` is.
    root: Option<PathBuf>,
}

/// The folders of the submodules in a repository's index.
struct Submodules {
    root: PathBuf,
    folders: Vec<String>,
}

type Signature = Vec<Option<(SystemTime, u64)>>;

struct Entry<T> {
    value: T,
    signature: Signature,
    checked: Instant,
}

type Entries<T> = LazyLock<Mutex<HashMap<PathBuf, Entry<T>>>>;

static POLICIES: Entries<Arc<Policy>> = LazyLock::new(Mutex::default);
static SUBMODULES: Entries<Arc<Submodules>> = LazyLock::new(Mutex::default);

fn remembered<T: Clone>(entries: &Entries<T>, repository: &Repository, signature: &Signature) -> Option<T> {
    let entries = entries.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = entries.get(repository.path())?;
    (entry.signature == *signature && entry.checked.elapsed() < LIFETIME).then(|| entry.value.clone())
}

fn remember<T>(entries: &Entries<T>, repository: &Repository, signature: Signature, value: T) {
    let entry = Entry { value, signature, checked: Instant::now() };
    entries.lock().unwrap_or_else(PoisonError::into_inner).insert(repository.path().to_owned(), entry);
}

/// The global options passed to every command a `Repository` runs.
///
/// git's builtin file-system monitor is kept when the user's configuration enables it as a boolean: it makes
/// `git status` fast in big repositories. Any other value, notably a hook *command*, is replaced by `false`.
///
/// The value is passed explicitly with `-c`, which overrides every configuration file, so a stale cache entry can
/// only cost speed, never run a command.
pub(crate) fn option(repository: &Repository) -> &'static str {
    if is_builtin_enabled(repository) { "core.fsmonitor=true" } else { "core.fsmonitor=false" }
}

pub(crate) fn is_builtin_enabled(repository: &Repository) -> bool {
    policy(repository).is_ok_and(|policy| policy.fsmonitor)
}

/// The repository has no registered submodules, so git does not need to enter any: one that it does not know about may
/// be there to have its configuration read.
pub(crate) fn has_submodules(repository: &Repository) -> bool {
    policy(repository).is_ok_and(|policy| policy.submodules)
}

/// Some contents may be missing until git downloads them.
pub(crate) fn is_partial(repository: &Repository) -> bool {
    policy(repository).is_ok_and(|policy| policy.partial)
}

/// The programs that reading the repository would run: the filters that its own configuration, or a submodule's,
/// defines.
pub(crate) fn programs(repository: &Repository) -> Result<Vec<String>, GitError> {
    programs_within(repository, 0)
}

fn programs_within(repository: &Repository, depth: usize) -> Result<Vec<String>, GitError> {
    let policy = policy(repository)?;
    let mut programs = policy.programs.clone();
    // Inside a submodule git enters all of them, registered or not.
    if policy.submodules || depth > 0 {
        let root = policy.root.as_deref().unwrap_or(repository.path());
        let submodules = submodules(repository, root)?;
        for folder in &submodules.folders {
            let submodule = Repository::new(submodules.root.join(folder), repository.runner().clone())
                .with_cancel(repository.cancel_token().clone());
            // A name that is not valid text (only on Linux): it cannot be looked at, but git can.
            let is_unreadable = submodule.path().to_string_lossy().contains('\u{fffd}');
            if !is_unreadable && !submodule.path().join(".git").exists() {
                continue;
            }
            if is_unreadable || depth == MAX_SUBMODULE_DEPTH {
                programs.push(format!("{folder}: …"));
                continue;
            }
            let inside = programs_within(&submodule, depth + 1)?;
            programs.extend(inside.into_iter().map(|program| format!("{folder}: {program}")));
        }
    }
    Ok(programs)
}

fn policy(repository: &Repository) -> Result<Arc<Policy>, GitError> {
    let signature = config_signature(repository);
    if let Some(policy) = remembered(&POLICIES, repository, &signature) {
        return Ok(policy);
    }
    // `git config` runs nothing, but an included file may never end.
    let run = |arguments: &[&str]| {
        let options = RunOptions {
            allow_failure: true,
            cancel: repository.cancel_token().clone(),
            timeout: Some(TIMEOUT),
            ..Default::default()
        };
        repository.runner().run(arguments, repository.path(), options)
    };
    // All of it: git's own search leaves out the names that are not valid text. Not remembered if git could not run
    // (e.g. it was cancelled).
    let (mut policy, has_worktree) = parse(&run(&["config", "--null", "--show-scope", "--list"])?.text());
    if has_worktree {
        let root = run(&["rev-parse", "--show-toplevel"])?.text();
        policy.root = Some(root.trim_end_matches(['\n', '\r'])).filter(|root| !root.is_empty()).map(PathBuf::from);
    }
    let policy = Arc::new(policy);
    if !policy.includes {
        remember(&POLICIES, repository, signature, policy.clone());
    }
    Ok(policy)
}

/// Reads `scope NUL key LF value NUL` records. The second result: `core.worktree` is set.
fn parse(output: &str) -> (Policy, bool) {
    let mut policy = Policy::default();
    let mut has_worktree = false;
    let mut filters: HashMap<&str, &str> = HashMap::new();
    let (mut hooks, mut own_hooks) = (HashSet::new(), Vec::new());
    let mut fields = output.split('\0');
    while let (Some(scope), Some(record)) = (fields.next(), fields.next()) {
        // Without a value it is a boolean set to true.
        let (key, value) = record.split_once('\n').unwrap_or((record, "true"));
        let is_own = matches!(scope, "local" | "worktree");
        // Only what is between the dots is as the user wrote it: git gives the rest in lower case.
        let section = key.split('.').next().unwrap_or_default();
        let name = key.rsplit('.').next().unwrap_or_default();
        match (section, name) {
            ("core", "fsmonitor") => {
                policy.fsmonitor = matches!(value.to_ascii_lowercase().as_str(), "true" | "yes" | "on" | "1");
            }
            ("core", "worktree") => has_worktree = true,
            ("submodule", "url" | "active") => policy.submodules |= is_own,
            ("include" | "includeif", "path") => policy.includes |= is_own,
            ("extensions", "partialclone") | ("remote", "promisor") => policy.partial = true,
            ("filter", "clean" | "smudge" | "process") if !is_own => drop(filters.insert(key, value)),
            ("filter", "clean" | "smudge" | "process") => {
                if !value.is_empty() && filters.get(key) != Some(&value) && !is_lfs(key, value) {
                    policy.programs.push(format!("{key} = {value}"));
                }
            }
            // Since git 2.54. Those in the folder of hooks are avoided with an option.
            ("hook", "event") if matches!(value, "post-index-change" | "reference-transaction") => {
                hooks.extend(key.strip_suffix(".event"));
            }
            ("hook", "command") if is_own => own_hooks.push((key, value)),
            // Git LFS, which the user may have for every repository, runs them in its own filter.
            ("lfs", "clean" | "smudge") if is_own && key.to_ascii_lowercase().starts_with("lfs.extension.") => {
                policy.programs.push(format!("{key} = {value}"));
            }
            _ => {}
        }
    }
    let runs = |key: &str| key.strip_suffix(".command").is_some_and(|hook| hooks.contains(hook));
    policy
        .programs
        .extend(own_hooks.iter().filter(|(key, _)| runs(key)).map(|(key, value)| format!("{key} = {value}")));
    (policy, has_worktree)
}

/// What `git lfs install --local` writes.
fn is_lfs(key: &str, value: &str) -> bool {
    matches!(
        (key, value),
        ("filter.lfs.clean", "git-lfs clean -- %f")
            | ("filter.lfs.smudge", "git-lfs smudge -- %f" | "git-lfs smudge --skip -- %f")
            | ("filter.lfs.process", "git-lfs filter-process" | "git-lfs filter-process --skip")
    )
}

/// The whole index, also when the repository is in a folder of its own working tree.
const INDEX: [&str; 6] = ["ls-files", "--stage", "-z", "--full-name", "--", ":/"];

fn submodules(repository: &Repository, root: &Path) -> Result<Arc<Submodules>, GitError> {
    let index = repository.local_git_directory().map(|folder| stamp(&folder.join("index")));
    let signature: Signature = index.into_iter().collect();
    if let Some(known) = remembered(&SUBMODULES, repository, &signature).filter(|known| known.root == root) {
        return Ok(known);
    }
    let options =
        RunOptions { cancel: repository.cancel_token().clone(), timeout: Some(TIMEOUT), ..Default::default() };
    let output = repository.runner().run(&INDEX, repository.path(), options)?.text();
    let links = output.split('\0').filter(|record| record.starts_with("160000 "));
    let folders = links.filter_map(|record| Some(record.split_once('\t')?.1.to_owned())).collect();
    let submodules = Arc::new(Submodules { root: root.to_owned(), folders });
    remember(&SUBMODULES, repository, signature, submodules.clone());
    Ok(submodules)
}

/// Dates and sizes of the configuration files.
fn config_signature(repository: &Repository) -> Signature {
    let environment = repository.runner().environment();
    let folder = |name: &str| environment.get(name).map(PathBuf::from);
    let home = folder("HOME").unwrap_or_else(paths::home);
    let files = [
        Some(folder("GIT_CONFIG_GLOBAL").unwrap_or_else(|| home.join(".gitconfig"))),
        Some(folder("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")).join("git/config")),
        repository.local_common_git_directory().map(|common| common.join("config")),
        repository.local_git_directory().map(|folder| folder.join("config.worktree")),
    ];
    files.into_iter().flatten().map(|file| stamp(&file)).collect()
}

fn stamp(file: &Path) -> Option<(SystemTime, u64)> {
    let metadata = std::fs::metadata(file).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}
