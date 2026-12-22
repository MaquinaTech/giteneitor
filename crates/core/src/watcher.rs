//! Watches several repositories and reports which ones changed, without polling.
//!
//! Events are grouped for `latency`, so a burst of changes (an `npm install`, a checkout) produces a single
//! notification. Besides each working tree, the watcher follows git folders that live elsewhere (linked worktrees and
//! submodules keep theirs in the main repository's `.git`), so a commit made from a terminal there is noticed too.
//!
//! macOS (FSEvents) and Windows (ReadDirectoryChangesW) watch a whole tree at no cost. Linux (inotify) needs one watch
//! per folder and limits how many a user has, so there the watcher walks the trees itself and leaves out the ignored
//! folders, which are usually most of them.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::event::{EventKind, ModifyKind};
use notify::{Config, Event, EventKindMask, RecommendedWatcher, Watcher};

use crate::{GitRunner, Repository, paths};

/// Changed repositories, as the paths given to the watcher.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub repos: HashSet<PathBuf>,
    /// Repositories with changes outside their git folder (project files). The rest only changed inside it (index,
    /// refs…), e.g. because of a git command.
    pub working_tree: HashSet<PathBuf>,
    /// Folders with changes per repository, relative to its root with `/` separators (`""` is the root itself).
    pub folders: HashMap<PathBuf, HashSet<String>>,
    /// Repositories for which the system lost events: refresh them completely.
    pub rescan: HashSet<PathBuf>,
}

impl Changes {
    fn mark_all<'a>(&mut self, repos: impl IntoIterator<Item = &'a PathBuf>) {
        for repo in repos {
            self.repos.insert(repo.clone());
            self.working_tree.insert(repo.clone());
            self.rescan.insert(repo.clone());
        }
    }
}

/// A watched folder: a working tree or a git folder, and the repositories it belongs to.
struct Root {
    /// The real path, as the system reports it.
    prefix: PathBuf,
    repos: Vec<PathBuf>,
    is_git_directory: bool,
}

/// Folders inside a git folder whose changes never affect what the app shows.
const IGNORED_GIT_FOLDERS: [&str; 3] = ["objects", "logs", "lfs"];
/// Working-tree folder ignored in every repository.
const IGNORED_FOLDER: &str = "node_modules";

/// What is watched and what is ignored. Shared with the thread that classifies the events.
pub(crate) struct Scope {
    /// Longest prefixes first, to give each event to the deepest root.
    roots: Vec<Root>,
    repos: Vec<PathBuf>,
    ignored: HashMap<PathBuf, Vec<String>>,
}

impl Scope {
    pub(crate) fn new(repos: &[PathBuf]) -> Self {
        let mut roots: Vec<Root> = Vec::new();
        let mut add = |prefix: PathBuf, repo: &PathBuf, is_git_directory: bool| {
            let same = |root: &&mut Root| root.prefix == prefix && root.is_git_directory == is_git_directory;
            match roots.iter_mut().find(same) {
                Some(root) if root.repos.contains(repo) => {}
                Some(root) => root.repos.push(repo.clone()),
                None => roots.push(Root { prefix, repos: vec![repo.clone()], is_git_directory }),
            }
        };
        for repo in repos {
            let root = paths::real_path(repo);
            // Only reads files: the runner is never used.
            let repository = Repository::new(repo, GitRunner::new(PathBuf::new(), Default::default()));
            let own = root.join(".git");
            let folders = [repository.local_git_directory(), repository.local_common_git_directory()];
            let folders = folders.into_iter().flatten().map(|folder| paths::real_path(&folder));
            // `.git` may point anywhere: only a git folder is watched, not the whole disk.
            for folder in folders.filter(|folder| *folder != own && is_git_directory(folder)) {
                add(folder, repo, true);
            }
            add(own, repo, true);
            add(root, repo, false);
        }
        roots.sort_by_key(|root| std::cmp::Reverse(root.prefix.components().count()));
        Self { roots, repos: repos.to_vec(), ignored: HashMap::new() }
    }

    /// `false` if they were already the ignored folders of `repo`.
    pub(crate) fn set_ignored(&mut self, repo: &Path, directories: &[String]) -> bool {
        let cleaned = directories.iter().map(|path| path.trim_end_matches('/').to_owned());
        let cleaned: Vec<String> = cleaned.filter(|path| !path.is_empty()).collect();
        self.ignored.insert(repo.to_owned(), cleaned.clone()) != Some(cleaned)
    }

    /// The watched folders that are not inside another one.
    #[cfg(any(not(target_os = "linux"), test))]
    pub(crate) fn top_folders(&self) -> Vec<&Path> {
        let mut result: Vec<&Path> = Vec::new();
        // Shortest first.
        for root in self.roots.iter().rev() {
            if !result.iter().any(|folder| root.prefix.starts_with(folder)) {
                result.push(&root.prefix);
            }
        }
        result
    }

    /// The deepest root that contains `path`, and `path` relative to it.
    fn locate<'a>(&self, path: &'a Path) -> Option<(&Root, &'a Path)> {
        self.roots.iter().find_map(|root| Some((root, path.strip_prefix(&root.prefix).ok()?)))
    }

    /// The repositories for which a change of `relative`, inside `root`, matters.
    fn interested<'a>(&'a self, root: &'a Root, relative: &Path) -> impl Iterator<Item = &'a PathBuf> {
        let skipped = if root.is_git_directory {
            is_ignored_in_git_directory(relative)
        } else {
            relative.components().any(|component| component.as_os_str() == IGNORED_FOLDER)
        };
        let relative = relative.to_owned();
        root.repos.iter().filter(move |repo| {
            let ignored = if root.is_git_directory { None } else { self.ignored.get(*repo) };
            !skipped && !ignored.into_iter().flatten().any(|folder| relative.starts_with(folder))
        })
    }

    pub(crate) fn add(&self, event: &Event, changes: &mut Changes) {
        if event.need_rescan() {
            if event.paths.is_empty() {
                changes.mark_all(&self.repos);
            }
            // Everything at or below the path (which may be above the roots) must be refreshed.
            for path in &event.paths {
                let affected = |root: &&Root| root.prefix.starts_with(path) || path.starts_with(&root.prefix);
                changes.mark_all(self.roots.iter().filter(affected).flat_map(|root| &root.repos));
            }
            return;
        }
        for path in &event.paths {
            self.add_path(path, event.kind, changes);
        }
    }

    fn add_path(&self, path: &Path, kind: EventKind, changes: &mut Changes) {
        let Some((root, relative)) = self.locate(path) else { return };
        let mut interested = self.interested(root, relative).peekable();
        if interested.peek().is_none() {
            return;
        }
        // Windows also reports a change of a folder when something changes in it, which has its own event.
        if cfg!(windows)
            && matches!(kind, EventKind::Modify(kind) if !matches!(kind, ModifyKind::Name(_)))
            && path.is_dir()
        {
            return;
        }
        let folder = relative.parent().map(slashed).unwrap_or_default();
        for repo in interested {
            changes.repos.insert(repo.clone());
            if !root.is_git_directory {
                changes.working_tree.insert(repo.clone());
                changes.folders.entry(repo.clone()).or_default().insert(folder.clone());
            }
        }
    }
}

/// Linked worktrees have `commondir` instead of `objects`.
fn is_git_directory(folder: &Path) -> bool {
    folder.join("HEAD").is_file() && (folder.join("objects").is_dir() || folder.join("commondir").is_file())
}

/// Submodules keep whole git folders in `modules/<name>`.
fn is_ignored_in_git_directory(relative: &Path) -> bool {
    let mut names = relative.components().map(Component::as_os_str);
    let is_ignored = |name: &std::ffi::OsStr| IGNORED_GIT_FOLDERS.iter().any(|ignored| name == *ignored);
    match names.next() {
        Some(first) if first == "modules" => names.any(is_ignored),
        Some(first) => is_ignored(first),
        None => false,
    }
}

fn slashed(path: &Path) -> String {
    let names: Vec<_> = path.components().map(|component| component.as_os_str().to_string_lossy()).collect();
    names.join("/")
}

type Shared<T> = Arc<Mutex<T>>;

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Watches from `start` until it is dropped.
pub struct RepoWatcher {
    scope: Shared<Scope>,
    backend: Shared<Option<Backend>>,
    thread: Option<JoinHandle<()>>,
}

impl RepoWatcher {
    /// Calls `handler`, on the watcher's own thread, with each group of changes in `repos`. `ignored` are folders of
    /// each repository, relative to its root (e.g. from `Repository::ignored_directories`), whose changes are not
    /// reported.
    pub fn start(
        repos: &[PathBuf], ignored: &HashMap<PathBuf, Vec<String>>, latency: Duration,
        handler: impl Fn(Changes) + Send + 'static,
    ) -> Result<Self, String> {
        let mut scope = Scope::new(repos);
        for (repo, directories) in ignored {
            scope.set_ignored(repo, directories);
        }
        let (sender, events) = mpsc::channel();
        let config = Config::default()
            // Not the reads: git itself reads the whole tree on every `status`.
            .with_event_kinds(EventKindMask::CORE)
            .with_fsevent_latency(latency)
            .with_follow_symlinks(false);
        let watcher = RecommendedWatcher::new(move |event| drop(sender.send(event)), config);
        let mut backend = Backend::new(watcher.map_err(|error| error.to_string())?);
        backend.watch_all(&scope)?;

        let scope = Arc::new(Mutex::new(scope));
        let backend = Arc::new(Mutex::new(Some(backend)));
        let thread = {
            let (scope, backend) = (scope.clone(), backend.clone());
            thread::Builder::new()
                .name("repo-watcher".to_owned())
                .spawn(move || deliver(&events, &scope, &backend, latency, handler))
                .map_err(|error| error.to_string())?
        };
        Ok(Self { scope, backend, thread: Some(thread) })
    }

    /// Replaces the ignored folders of `repo`. Call it again after `.gitignore` changes.
    pub fn set_ignored_directories(&self, repo: &Path, directories: &[String]) {
        let mut scope = lock(&self.scope);
        if scope.set_ignored(repo, directories)
            && let Some(backend) = &mut *lock(&self.backend)
        {
            backend.update(&scope, repo);
        }
    }

    /// Repositories that are not watched completely because the system's limit was reached (Linux:
    /// `fs.inotify.max_user_watches`). Refresh them when the user looks at them.
    pub fn incomplete(&self) -> HashSet<PathBuf> {
        lock(&self.backend).as_ref().map(|backend| backend.incomplete.clone()).unwrap_or_default()
    }
}

impl Drop for RepoWatcher {
    fn drop(&mut self) {
        // Dropping the system's watcher closes the channel, which ends the thread. The lock is released first: the
        // system's watcher waits for its own thread.
        let backend = lock(&self.backend).take();
        drop(backend);
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != thread::current().id()
        {
            thread.join().ok();
        }
    }
}

/// Groups the events of `latency` seconds and reports them, until the channel is closed.
fn deliver(
    events: &Receiver<notify::Result<Event>>, scope: &Mutex<Scope>, backend: &Mutex<Option<Backend>>,
    latency: Duration, handler: impl Fn(Changes),
) {
    while let Ok(first) = events.recv() {
        let deadline = Instant::now() + latency;
        let mut changes = Changes::default();
        let mut next = Some(first);
        while let Some(event) = next {
            // An error means that something may have been missed.
            let event = event.unwrap_or_else(|error| {
                let event = Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
                error.paths.into_iter().fold(event, Event::add_path)
            });
            let scope = lock(scope);
            if let Some(backend) = &mut *lock(backend) {
                backend.follow(&event, &scope, &mut changes);
            }
            scope.add(&event, &mut changes);
            drop(scope);
            next = match events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
        }
        if !changes.repos.is_empty() {
            handler(changes);
        }
    }
}

struct Backend {
    watcher: RecommendedWatcher,
    /// Linux: every folder with a watch.
    #[cfg(target_os = "linux")]
    folders: std::collections::BTreeSet<PathBuf>,
    incomplete: HashSet<PathBuf>,
}

#[cfg(not(target_os = "linux"))]
impl Backend {
    fn new(watcher: RecommendedWatcher) -> Self {
        Self { watcher, incomplete: HashSet::new() }
    }

    fn watch_all(&mut self, scope: &Scope) -> Result<(), String> {
        let folders: Vec<&Path> = scope.top_folders().into_iter().filter(|folder| folder.exists()).collect();
        let operations = folders.iter().map(notify::PathOp::watch_recursive).collect();
        if self.watcher.update_paths(operations).is_ok() {
            return Ok(());
        }
        // It stops at the first one that cannot be watched (a network drive): the others are, one by one.
        for folder in folders {
            if self.watcher.watch(folder, notify::RecursiveMode::Recursive).is_err() {
                let below = scope.roots.iter().filter(|root| root.prefix.starts_with(folder));
                self.incomplete.extend(below.flat_map(|root| root.repos.iter().cloned()));
            }
        }
        Ok(())
    }

    fn update(&mut self, _scope: &Scope, _repo: &Path) {}

    fn follow(&mut self, _event: &Event, _scope: &Scope, _changes: &mut Changes) {}
}

#[cfg(target_os = "linux")]
impl Backend {
    fn new(watcher: RecommendedWatcher) -> Self {
        Self { watcher, folders: Default::default(), incomplete: HashSet::new() }
    }

    fn watch_all(&mut self, scope: &Scope) -> Result<(), String> {
        for root in &scope.roots {
            self.watch_tree(&root.prefix, scope, &mut |_| {});
        }
        Ok(())
    }

    /// Adds a watch to `folder` and every folder below it that matters, and calls `added` with each.
    fn watch_tree(&mut self, folder: &Path, scope: &Scope, added: &mut dyn FnMut(&Path)) {
        let mut pending = vec![folder.to_owned()];
        while let Some(folder) = pending.pop() {
            let Some((root, relative)) = scope.locate(&folder) else { continue };
            if scope.interested(root, relative).next().is_none() {
                continue;
            }
            if !self.folders.contains(&folder) {
                match self.watcher.watch(&folder, notify::RecursiveMode::NonRecursive) {
                    Ok(()) => {
                        added(&folder);
                        self.folders.insert(folder.clone());
                    }
                    Err(error) if matches!(error.kind, notify::ErrorKind::MaxFilesWatch) => {
                        self.incomplete.extend(root.repos.iter().cloned());
                        return;
                    }
                    // It was deleted meanwhile, or cannot be read.
                    Err(_) => continue,
                }
            }
            // `file_type` does not follow symbolic links.
            let children = std::fs::read_dir(&folder).into_iter().flatten().flatten();
            let folders = children.filter(|child| child.file_type().is_ok_and(|kind| kind.is_dir()));
            pending.extend(folders.map(|child| child.path()));
        }
    }

    /// Removes the watches of `folder` and everything below it.
    fn unwatch_tree(&mut self, folder: &Path) {
        // Paths sort by components, so a folder is followed by its descendants.
        let below = self.folders.range::<Path, _>((std::ops::Bound::Included(folder), std::ops::Bound::Unbounded));
        let below: Vec<PathBuf> = below.take_while(|path| path.starts_with(folder)).cloned().collect();
        for path in below {
            // It fails if the folder was deleted: the system already removed its watch.
            self.watcher.unwatch(&path).ok();
            self.folders.remove(&path);
        }
    }

    /// Applies new ignored folders of `repo`: stops watching them and starts watching those no longer ignored.
    fn update(&mut self, scope: &Scope, repo: &Path) {
        let Some(root) = scope.roots.iter().find(|root| !root.is_git_directory && root.repos.iter().any(|r| r == repo))
        else {
            return;
        };
        for ignored in scope.ignored.get(repo).into_iter().flatten() {
            let folder = root.prefix.join(ignored);
            // Another root may be inside (a worktree in an ignored folder) and still need its watches.
            if !scope.roots.iter().any(|other| other.prefix.starts_with(&folder)) {
                self.unwatch_tree(&folder);
            }
        }
        self.incomplete.remove(repo);
        self.watch_tree(&root.prefix, scope, &mut |_| {});
    }

    /// Follows the folders that appear and disappear. What was created in a new folder before its watch existed is
    /// reported too.
    fn follow(&mut self, event: &Event, scope: &Scope, changes: &mut Changes) {
        use notify::event::RenameMode;
        match event.kind {
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
                for path in &event.paths {
                    self.unwatch_tree(path);
                }
            }
            EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
                for path in event.paths.iter().filter(|path| path.is_dir() && !path.is_symlink()) {
                    let mut added = Vec::new();
                    self.watch_tree(path, scope, &mut |folder| added.push(folder.to_owned()));
                    for folder in added {
                        // Any name inside stands for "something changed in this folder".
                        scope.add_path(&folder.join("*"), event.kind, changes);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Says when something changes in a folder that is not a repository.
pub struct FolderWatcher(#[allow(dead_code)] RecommendedWatcher);

impl FolderWatcher {
    /// `None` if the system cannot do it.
    pub fn start(folder: &Path, on_change: impl Fn() + Send + 'static) -> Option<Self> {
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            // On Linux reading a file is an event too.
            if event.is_ok_and(|event| !event.kind.is_access()) {
                on_change();
            }
        })
        .ok()?;
        watcher.watch(folder, notify::RecursiveMode::Recursive).ok()?;
        Some(Self(watcher))
    }
}
