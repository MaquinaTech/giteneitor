//! Live state of a repository and its operations.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use giteneitor_core::{
    Branch, CancelToken, ChangeKind, ConflictSide, ErrorKind, FileChange, GitError, GitRunner, HeadState,
    HostingService, MAX_DIFF_BYTES, MergeResult, Operation, RepoStatus, Repository, Review, UntrackedFiles, Version,
    has_conflict_markers, linked_worktrees,
};

use crate::agents::{Answer, Comment};
use crate::app::{App, Question, ToastAction};
use crate::conflict::Conflict;
use crate::document::{Document, Selection, visible};
use crate::github::{Published, PullRequest};
use crate::tasks::{Queue, Signal, blocking, sleep, spawn};
use crate::ui::{Activity, Strings, ToastStyle};
use crate::worktrees::worktree_name;

/// A row of the changes list: the same file can be both staged and unstaged.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Item {
    pub path: String,
    pub staged: bool,
}

/// The selected files, where a range starts and where the keyboard is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selected {
    pub items: Vec<Item>,
    pub anchor: Option<Item>,
    pub cursor: Option<Item>,
}

/// What the right pane knows about the selected file.
#[derive(Clone, Default)]
pub enum DiffState {
    #[default]
    Nothing,
    Loading,
    Error(String),
    Loaded(Rc<LoadedDiff>),
    Conflict(Rc<Conflict>),
    /// A conflict without text to choose from.
    WholeConflict,
}

pub struct LoadedDiff {
    pub item: Item,
    pub document: Arc<Document>,
    /// Bytes of a binary file, and the file itself if it is an image that can be shown.
    pub size: Option<u64>,
    pub image: Option<PathBuf>,
    pub selection: Cell<Selection>,
    /// The user wants to see a very large diff.
    pub show_all: Cell<bool>,
    /// It is of the whole branch and, then, only since the last review. And the version of the file that it shows.
    pub is_review: bool,
    pub since_review: bool,
    pub seen: Option<Version>,
}

/// How long the changes of an own operation keep arriving after it ends.
const ECHO: Duration = Duration::from_millis(600);

/// Images bigger than this are not previewed.
const MAX_IMAGE_BYTES: u64 = 10_000_000;

pub struct RepoModel {
    pub path: PathBuf,
    /// The same without links, as the agents see it.
    pub real_path: PathBuf,
    pub name: String,
    pub group: RefCell<Option<String>>,
    /// The repository that this one is a worktree of.
    pub main: RefCell<Option<PathBuf>>,
    /// Its own worktrees, to notice the new ones.
    worktrees: RefCell<Option<Vec<PathBuf>>>,
    app: Weak<App>,
    repository: RefCell<Repository>,

    pub status: RefCell<Option<Rc<RepoStatus>>>,
    /// Merge, rebase, cherry-pick… stopped half-way.
    pub operation: Cell<Option<Operation>>,
    /// What is running now ("Pushing…").
    pub activity: Cell<Activity>,
    pub error: RefCell<Option<String>>,
    /// The programs of its own configuration that the user has not allowed. While there are any it is not read.
    pub programs: RefCell<Vec<String>>,
    /// Web page of the repository's main remote.
    pub web: RefCell<Option<String>>,
    main_remote: RefCell<Option<String>>,
    /// The main remote's (`main`, `develop`…).
    pub default_branch: RefCell<Option<String>>,
    pub branches: RefCell<Rc<Vec<Branch>>>,
    /// `branches` was read: a repository without commits has none.
    pub branches_loaded: Cell<bool>,
    pub selected: RefCell<Selected>,
    pub diff: RefCell<DiffState>,
    /// The conflicts that were opened, by path: what was chosen is kept while other files are looked at.
    conflicts: RefCell<HashMap<String, Rc<Conflict>>>,
    /// The whole branch is on the screen, not only what is not committed.
    pub reviewing: Cell<bool>,
    pub review: RefCell<Option<Rc<Review>>>,
    /// What it is compared with (`origin/main`).
    pub review_base: RefCell<String>,
    pub review_error: RefCell<Option<String>>,
    pub review_selected: RefCell<Option<String>>,
    /// Everything of a reviewed file that changed, not only what changed since.
    pub review_whole: Cell<bool>,
    /// Counts the reviews asked for, and whether one of them wants the diff read again.
    /// A review is running, another one has to follow it, and one is in the queue of those that nobody waits for.
    pub review_loads: Cell<bool>,
    pub review_again: Cell<bool>,
    pub review_waits: Cell<bool>,
    pub review_reload: Cell<bool>,
    pub marks: Rc<Queue>,
    pub comments: RefCell<Vec<Comment>>,
    pub answers: RefCell<HashMap<String, Answer>>,
    /// The comment that is being written. Its text is only in the interface.
    pub composing: RefCell<Option<Comment>>,
    /// The comment whose lines will be shown when its diff is.
    pub wanted_line: RefCell<Option<Comment>>,
    pub pull_request: RefCell<Option<PullRequest>>,
    /// What it was asked for, and when.
    pub pull_request_asked: RefCell<Option<(Published, Instant)>>,
    pub message: RefCell<String>,
    /// The recent message shown while going through them with the arrows.
    history_index: Cell<Option<usize>>,
    /// Folders that the watcher skips, so that build output does not cause refreshes.
    pub ignored: RefCell<Option<Vec<String>>>,

    refreshing: Cell<bool>,
    refresh_again: Cell<bool>,
    /// How many times the status was asked for and, of those, which one was read last.
    asked: Cell<u64>,
    read: Cell<u64>,
    refreshed: Rc<Signal>,
    /// A refresh will follow the running operation, or the one that has just ended.
    checks_later: Cell<bool>,
    reload_diff: Cell<bool>,
    /// Counts the diffs asked for: only the last one is shown.
    diff_request: Cell<u64>,
    operations: Rc<Queue>,
    cancel: RefCell<Option<CancelToken>>,
    is_committing: Cell<bool>,
    /// When the last own operation ended, to ignore the echo of its changes inside `.git`.
    operation_end: Cell<Option<Instant>>,
    /// Changes arrived while the app was in the background: refresh when it becomes active.
    is_stale: Cell<bool>,
    ignored_loaded: Cell<Option<(Instant, SystemTime)>>,
    ignored_outdated: Cell<bool>,
    working_tree_event: Cell<bool>,
    remote_loaded: Cell<bool>,
    /// It was asked for, and the answer came.
    pub remote_known: Cell<bool>,
}

impl RepoModel {
    pub fn new(
        app: &Rc<App>, path: PathBuf, group: Option<String>, main: Option<PathBuf>, runner: GitRunner,
    ) -> Rc<Self> {
        let repository = Repository::new(&path, runner);
        Rc::new(Self {
            name: worktree_name(&path, main.as_deref()).filter(|_| main.is_some()).unwrap_or_else(|| repository.name()),
            real_path: fs::canonicalize(&path).unwrap_or_else(|_| path.clone()),
            path,
            group: RefCell::new(group),
            main: RefCell::new(main),
            worktrees: RefCell::default(),
            app: Rc::downgrade(app),
            repository: RefCell::new(repository),
            status: RefCell::default(),
            operation: Cell::default(),
            activity: Cell::new(Activity::None),
            error: RefCell::default(),
            programs: RefCell::default(),
            web: RefCell::default(),
            main_remote: RefCell::default(),
            default_branch: RefCell::default(),
            branches: RefCell::default(),
            branches_loaded: Cell::default(),
            selected: RefCell::default(),
            diff: RefCell::default(),
            conflicts: RefCell::default(),
            reviewing: Cell::default(),
            review: RefCell::default(),
            review_base: RefCell::default(),
            review_error: RefCell::default(),
            review_selected: RefCell::default(),
            review_whole: Cell::default(),
            review_loads: Cell::default(),
            review_again: Cell::default(),
            review_waits: Cell::default(),
            review_reload: Cell::default(),
            marks: Rc::default(),
            comments: RefCell::default(),
            answers: RefCell::default(),
            composing: RefCell::default(),
            wanted_line: RefCell::default(),
            pull_request: RefCell::default(),
            pull_request_asked: RefCell::default(),
            message: RefCell::default(),
            history_index: Cell::default(),
            ignored: RefCell::default(),
            refreshing: Cell::default(),
            refresh_again: Cell::default(),
            asked: Cell::default(),
            read: Cell::default(),
            refreshed: Rc::default(),
            checks_later: Cell::default(),
            reload_diff: Cell::default(),
            diff_request: Cell::default(),
            operations: Rc::default(),
            cancel: RefCell::default(),
            is_committing: Cell::default(),
            operation_end: Cell::default(),
            is_stale: Cell::default(),
            ignored_loaded: Cell::default(),
            ignored_outdated: Cell::default(),
            working_tree_event: Cell::default(),
            remote_loaded: Cell::default(),
            remote_known: Cell::default(),
        })
    }

    /// The app outlives its repositories, except while it closes.
    pub fn app(&self) -> Option<Rc<App>> {
        self.app.upgrade()
    }

    pub fn changed(&self) {
        if let Some(app) = self.app() {
            app.changed();
        }
    }

    pub fn is_worktree(&self) -> bool {
        self.main.borrow().is_some()
    }

    /// The repository itself, or the one that this is a worktree of. They share the branches and the configuration.
    pub fn family(&self) -> PathBuf {
        self.main.borrow().clone().unwrap_or_else(|| self.path.clone())
    }

    pub fn repository(&self) -> Repository {
        let settings = self.app().map(|app| app.settings.borrow().allowed_programs.clone()).unwrap_or_default();
        let allowed = settings.get(&*self.family().to_string_lossy()).cloned().unwrap_or_default();
        self.repository.borrow().allowing(allowed)
    }

    /// Reading it would run programs that the user has not allowed.
    pub fn needs_permission(&self) -> bool {
        !self.programs.borrow().is_empty()
    }

    /// The user allowed the programs that are on the screen. If there are others by now, it asks again.
    pub fn allow_programs(self: &Rc<Self>) {
        let Some(app) = self.app() else { return };
        let (path, programs) = (self.family().to_string_lossy().into_owned(), self.programs.borrow().clone());
        app.update_settings(|settings| drop(settings.allowed_programs.insert(path, programs)));
        self.refresh(true);
        let this = self.clone();
        spawn(async move { this.load_remote(true).await });
    }

    pub fn set_runner(&self, runner: GitRunner) {
        *self.repository.borrow_mut() = Repository::new(&self.path, runner);
    }

    // MARK: State

    pub fn status(&self) -> Rc<RepoStatus> {
        self.status.borrow().clone().unwrap_or_default()
    }

    pub fn head(&self) -> HeadState {
        self.status.borrow().as_ref().map(|status| status.head.clone()).unwrap_or_default()
    }

    pub fn change_count(&self) -> usize {
        self.status.borrow().as_ref().map_or(0, |status| status.changes.len())
    }

    pub fn is_busy(&self) -> bool {
        self.activity.get() != Activity::None
    }

    fn is_selected(&self) -> bool {
        self.app().is_some_and(|app| app.is_selected(&self.path))
    }

    pub fn is_on_protected_branch(&self) -> bool {
        let branch = self.head().branch;
        branch.zip(self.app()).is_some_and(|(branch, app)| app.settings.borrow().is_protected(&branch))
    }

    /// Protected branches can be pushed too, after a confirmation.
    pub fn can_push(&self) -> bool {
        let head = self.head();
        head.branch.is_some()
            && head.commit.is_some()
            && self.operation.get().is_none()
            && (head.upstream.is_none() || head.ahead > 0)
    }

    /// Without an upstream, or with one whose remote branch was deleted, there is nothing to pull.
    pub fn can_pull(&self) -> bool {
        let head = self.head();
        head.upstream.is_some() && !head.upstream_gone && self.operation.get().is_none()
    }

    /// Pushing publishes the branch: it has no upstream, or its remote branch was deleted.
    pub fn push_publishes(&self) -> bool {
        let head = self.head();
        head.branch.is_some() && (head.upstream.is_none() || head.upstream_gone)
    }

    pub fn is_rebase(&self) -> bool {
        self.operation.get() == Some(Operation::Rebase)
    }

    pub fn can_merge(&self) -> bool {
        self.head().commit.is_some() && self.operation.get().is_none()
    }

    pub fn can_commit(&self) -> bool {
        let status = self.status();
        !self.is_busy()
            && !self.is_committing.get()
            && !status.is_clean()
            && status.conflicted().next().is_none()
            && matches!(self.operation.get(), None | Some(Operation::Merge))
            && !self.message.borrow().trim().is_empty()
    }

    pub fn can_commit_and_push(&self) -> bool {
        self.can_commit() && self.head().branch.is_some() && self.operation.get().is_none()
    }

    pub fn pull_request_url(&self) -> Option<String> {
        let head = self.head();
        let has_one = self.pull_request.borrow().as_ref().is_some_and(PullRequest::is_open);
        if head.upstream.is_none() || head.upstream_gone || self.is_on_protected_branch() || has_one {
            return None;
        }
        self.pull_request_url_for(&head.branch?)
    }

    fn pull_request_url_for(&self, branch: &str) -> Option<String> {
        giteneitor_core::pull_request_url(self.web.borrow().as_ref()?, branch)
    }

    pub fn hosting(&self) -> Option<HostingService> {
        HostingService::from_web_url(self.web.borrow().as_ref()?)
    }

    // MARK: Reading

    /// Reads the status again. If a refresh is running, another one follows it. `reload_diff` also reloads the diff if
    /// the status does not change (e.g. a file that was already modified was edited).
    pub fn refresh(self: &Rc<Self>, reload_diff: bool) {
        if reload_diff {
            self.reload_diff.set(true);
        }
        if self.refreshing.replace(true) {
            self.refresh_again.set(true);
            return;
        }
        let this = self.clone();
        spawn(async move {
            loop {
                this.refresh_again.set(false);
                let count = this.asked.get() + 1;
                this.asked.set(count);
                this.load_status().await;
                this.read.set(count);
                this.refreshed.notify();
                if !this.refresh_again.get() {
                    break;
                }
                // A burst of file events (a build, a dev server) refreshes at most twice a second.
                sleep(Duration::from_millis(500)).await;
            }
            this.refreshing.set(false);
        });
    }

    /// Waits for a status asked for from now on, not for all the refreshes: files that change all the time never let
    /// those end.
    pub async fn refresh_now(self: &Rc<Self>) {
        let wanted = self.asked.get() + 1;
        self.refresh(false);
        while self.read.get() < wanted {
            self.refreshed.wait().await;
        }
    }

    /// Refreshes once the running operation, and the echo of its changes, are over.
    fn check_later(self: &Rc<Self>) {
        if self.checks_later.replace(true) {
            return;
        }
        let this = self.clone();
        spawn(async move {
            while this.is_busy() || this.is_echo() {
                sleep(ECHO).await;
            }
            this.checks_later.set(false);
            this.refresh(false);
        });
    }

    fn is_echo(&self) -> bool {
        self.operation_end.get().is_some_and(|end| end.elapsed() < ECHO)
    }

    /// Refreshes if files changed while the app was in the background.
    pub fn refresh_if_stale(self: &Rc<Self>) {
        if self.is_stale.replace(false) {
            self.refresh(false);
        }
    }

    /// The watcher noticed changes in `folders`, relative to the root. `working_tree`: project files changed, not only
    /// `.git`. `rescan`: events were lost, so anything may have changed.
    pub fn files_changed(self: &Rc<Self>, working_tree: bool, folders: &HashSet<String>, rescan: bool) {
        if rescan || self.affects_diff(working_tree, folders) {
            self.reload_diff.set(true);
        }
        if working_tree {
            self.working_tree_event.set(true);
            if rescan || self.gitignore_changed(folders) {
                self.ignored_outdated.set(true);
            }
        }
        // In the background nothing runs: the repository is refreshed when the app becomes active.
        if !self.app().is_some_and(|app| app.is_active()) {
            self.is_stale.set(true);
            return;
        }
        // The running operation refreshes when it ends, and changes inside `.git` right after one are usually its echo.
        // But another program may be working too.
        if self.is_busy() || (!working_tree && !rescan && self.is_echo()) {
            self.check_later();
            return;
        }
        self.refresh(false);
    }

    fn affects_diff(&self, working_tree: bool, folders: &HashSet<String>) -> bool {
        if self.reviewing.get() {
            return self.review_selected.borrow().as_ref().is_some_and(|path| folders.contains(folder_of(path)));
        }
        let selected = self.selected.borrow();
        let [item] = selected.items.as_slice() else { return false };
        // The staged version only changes with the index, inside `.git`.
        if item.staged { !working_tree } else { folders.contains(folder_of(&item.path)) }
    }

    /// A `.gitignore` in one of the changed folders is newer than the list of ignored folders.
    fn gitignore_changed(&self, folders: &HashSet<String>) -> bool {
        let Some((_, loaded)) = self.ignored_loaded.get() else { return false };
        folders.iter().any(|folder| {
            let modified = fs::metadata(self.path.join(folder).join(".gitignore")).and_then(|data| data.modified());
            modified.is_ok_and(|modified| modified > loaded)
        })
    }

    async fn load_status(self: &Rc<Self>) {
        let reload_diff = self.reload_diff.replace(false);
        let from_working_tree = self.working_tree_event.replace(false);
        let repository = self.repository();
        let result = blocking(move || {
            let worktrees = linked_worktrees(repository.path());
            Ok((repository.status(UntrackedFiles::All)?, repository.operation_in_progress()?, worktrees))
        })
        .await;
        let (status, operation, worktrees): (RepoStatus, _, _) = match result {
            Ok(result) => result,
            Err(error) => {
                let error: GitError = error;
                *self.error.borrow_mut() = Some(error.to_string());
                if error.kind() == ErrorKind::NeedsPermission {
                    let repository = self.repository();
                    *self.programs.borrow_mut() = blocking(move || repository.programs()).await.unwrap_or_default();
                    // Nothing of what was read before is shown or can be used.
                    self.status.take();
                    self.operation.set(None);
                    self.review.take();
                    self.reviewing.set(false);
                    self.reconcile_selection(true);
                }
                if !self.path.exists()
                    && let Some(app) = self.app()
                {
                    app.repository_vanished();
                }
                self.changed();
                return;
            }
        };
        let before = self.selected_change().map(|(change, _)| change);
        let is_new = self.status.borrow().as_deref() != Some(&status);
        if is_new {
            *self.status.borrow_mut() = Some(Rc::new(status));
        }
        self.operation.set(operation);
        *self.error.borrow_mut() = None;
        self.programs.take();
        self.reconcile_selection(reload_diff || self.selected_change().map(|(change, _)| change) != before);
        self.update_review(is_new, reload_diff);
        self.changed();
        if self.is_selected() {
            self.load_pull_request();
        }
        // An agent created a worktree, or deleted it.
        if self.worktrees.replace(Some(worktrees.clone())).is_some_and(|before| before != worktrees)
            && let Some(app) = self.app()
        {
            app.repository_vanished();
        }
        // File events that changed nothing come from ignored folders that the watcher does not know yet (a new build
        // folder): read the list again, at most every 30 seconds.
        let is_old = self.ignored_loaded.get().is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(30));
        let has_none = self.ignored.borrow().is_none();
        if has_none || self.ignored_outdated.get() || (from_working_tree && !is_new && is_old) {
            self.load_ignored().await;
        }
    }

    async fn load_ignored(&self) {
        self.ignored_outdated.set(false);
        self.ignored_loaded.set(Some((Instant::now(), SystemTime::now())));
        let repository = self.repository();
        let Ok(ignored) = blocking(move || repository.ignored_directories()).await else { return };
        *self.ignored.borrow_mut() = Some(ignored.clone());
        if let Some(app) = self.app() {
            app.set_ignored(&self.path, ignored);
        }
    }

    /// The main remote, its web page and its default branch. Read once, when the repository is first selected.
    pub async fn load_remote(self: &Rc<Self>, again: bool) {
        if self.remote_loaded.replace(true) && !again {
            return;
        }
        let repository = self.repository();
        let read = blocking(move || {
            let remote = repository.main_remote().ok()??;
            let web = repository.web_url(&remote).ok().flatten();
            let branch = repository.default_branch(&remote).ok().flatten();
            Some((remote, web, branch))
        });
        let (remote, web, branch) =
            read.await.map_or((None, None, None), |(remote, web, branch)| (Some(remote), web, branch));
        *self.main_remote.borrow_mut() = remote;
        *self.web.borrow_mut() = web;
        self.remote_known.set(true);
        let is_new = self.default_branch.replace(branch.clone()) != branch;
        self.update_review(is_new, false);
        self.changed();
    }

    pub async fn load_branches(&self) {
        let repository = self.repository();
        if let Ok(branches) = blocking(move || repository.branches()).await {
            *self.branches.borrow_mut() = Rc::new(branches);
        }
        self.branches_loaded.set(true);
        self.changed();
    }

    /// The branch that changes are usually merged from, and its name on the main remote (`main`, `origin/main`): the
    /// one in the preferences, or the remote's default one.
    pub fn base_branch(&self) -> Option<(String, String)> {
        let chosen = self.app()?.settings.borrow().merge_source_branch.trim().to_owned();
        let branch =
            Some(chosen).filter(|chosen| !chosen.is_empty()).or_else(|| self.default_branch.borrow().clone())?;
        let remote = self.on_remote(&branch);
        Some((branch, remote))
    }

    /// The name of a branch on the main remote, if there is any.
    pub fn on_remote(&self, branch: &str) -> String {
        self.main_remote.borrow().as_ref().map_or_else(|| branch.to_owned(), |remote| format!("{remote}/{branch}"))
    }

    // MARK: Selection

    /// The files in the order of the list: conflicts, staged and unstaged.
    pub fn items(&self) -> Vec<Item> {
        let status = self.status();
        let item = |staged| move |change: &FileChange| Item { path: change.path.clone(), staged };
        let shown = |changes: Vec<Item>| changes.into_iter().take(crate::view::MAX_ROWS);
        shown(status.conflicted().map(item(false)).collect())
            .chain(shown(status.staged().map(item(true)).collect()))
            .chain(shown(status.unstaged().map(item(false)).collect()))
            .collect()
    }

    /// Selects a file as a click does: alone, up to it (`extend`), or adding or removing it (`toggle`).
    pub fn select(self: &Rc<Self>, item: Item, extend: bool, toggle: bool) {
        let mut selected = self.selected.borrow().clone();
        if extend && let Some(anchor) = &selected.anchor {
            let items = self.items();
            let position = |wanted: &Item| items.iter().position(|other| other == wanted);
            if let (Some(from), Some(to)) = (position(anchor), position(&item)) {
                selected.items = items[from.min(to)..=from.max(to)].to_vec();
            }
        } else if toggle {
            match selected.items.iter().position(|other| *other == item) {
                Some(index) => drop(selected.items.remove(index)),
                None => selected.items.push(item.clone()),
            }
            selected.anchor = Some(item.clone());
        } else {
            selected.items = vec![item.clone()];
            selected.anchor = Some(item.clone());
        }
        selected.cursor = Some(item);
        self.set_selected(selected);
    }

    pub fn select_all(self: &Rc<Self>) {
        let cursor = self.selected.borrow().cursor.clone();
        self.set_selected(Selected { items: self.items(), anchor: cursor.clone(), cursor });
    }

    /// Moves the selection up or down the list and returns the file it is on now.
    pub fn move_selection(self: &Rc<Self>, step: i32, extend: bool) -> Option<Item> {
        let items = self.items();
        let cursor = self.selected.borrow().cursor.clone();
        let current = cursor.and_then(|cursor| items.iter().position(|item| *item == cursor));
        let next = match current {
            Some(index) => index.saturating_add_signed(step as isize).min(items.len().checked_sub(1)?),
            None => 0,
        };
        let item = items.get(next)?.clone();
        self.select(item.clone(), extend, false);
        Some(item)
    }

    fn set_selected(self: &Rc<Self>, selected: Selected) {
        let is_same = self.selected.borrow().items == selected.items;
        *self.selected.borrow_mut() = selected;
        if !is_same {
            self.load_diff();
        }
        self.changed();
    }

    /// The selected file, when it is only one, and whether it is its staged version.
    pub fn selected_change(&self) -> Option<(FileChange, bool)> {
        let selected = self.selected.borrow();
        let [item] = selected.items.as_slice() else { return None };
        let status = self.status();
        Some((status.changes.iter().find(|change| change.path == item.path)?.clone(), item.staged))
    }

    pub fn selected_changes(&self) -> Vec<(FileChange, bool)> {
        let status = self.status();
        let find =
            |item: &Item| Some((status.changes.iter().find(|change| change.path == item.path)?.clone(), item.staged));
        self.selected.borrow().items.iter().filter_map(find).collect()
    }

    /// Keeps the selection on files that still exist, following them between "Staged" and "Unstaged", and loads the
    /// diff again if needed.
    fn reconcile_selection(self: &Rc<Self>, reload_diff: bool) {
        let status = self.status();
        let follow = |item: &Item| {
            let change = status.changes.iter().find(|change| change.path == item.path)?;
            let in_staged = change.staged.is_some() && !change.is_conflicted();
            let in_unstaged = change.unstaged.is_some() || change.is_conflicted();
            let is_valid = if item.staged { in_staged } else { in_unstaged };
            Some(Item { path: item.path.clone(), staged: item.staged == is_valid })
        };
        self.conflicts.borrow_mut().retain(|path, _| status.conflicted().any(|change| change.path == *path));
        let selected = self.selected.borrow().clone();
        let mut items: Vec<Item> = Vec::new();
        for item in selected.items.iter().filter_map(follow) {
            if !items.contains(&item) {
                items.push(item);
            }
        }
        let is_same = items == selected.items;
        let (anchor, cursor) = (selected.anchor.as_ref().and_then(follow), selected.cursor.as_ref().and_then(follow));
        *self.selected.borrow_mut() = Selected { items, anchor, cursor };
        if !is_same || reload_diff {
            self.load_diff();
        }
    }

    // MARK: Diff

    /// Reads something apart from the queue of operations.
    pub async fn read<T: Send + 'static>(
        &self, work: impl FnOnce(&Repository) -> Result<T, GitError> + Send + 'static,
    ) -> Result<T, GitError> {
        let repository = self.repository();
        blocking(move || work(&repository)).await
    }

    /// Another repository was selected: the diff and the branches are dropped to free memory. They are read again when
    /// they are needed.
    pub fn deselected(&self) {
        self.diff_request.set(self.diff_request.get() + 1);
        *self.diff.borrow_mut() = DiffState::Nothing;
        self.conflicts.borrow_mut().retain(|_, conflict| conflict.chosen() > 0);
        self.branches.take();
        self.branches_loaded.set(false);
        self.composing.take();
    }

    pub fn load_diff(self: &Rc<Self>) {
        let request = self.diff_request.get() + 1;
        self.diff_request.set(request);
        let is_review = self.reviewing.get();
        let selected = self.shown_change().filter(|(change, _)| !change.is_directory());
        let Some((change, staged)) = selected.filter(|_| self.is_selected()) else {
            *self.diff.borrow_mut() = DiffState::Nothing;
            self.changed();
            return;
        };
        if change.is_conflicted() && !is_review {
            self.load_conflict(change.path, request);
            return;
        }
        let item = Item { path: change.path.clone(), staged };
        let since_review = self.shows_since_review();
        let base = self.review.borrow().as_ref().filter(|_| is_review).map(|review| review.base.clone());
        let previous = match &*self.diff.borrow() {
            DiffState::Loaded(loaded)
                if loaded.item == item
                    && loaded.is_review == is_review
                    && (!is_review || loaded.since_review == since_review) =>
            {
                Some(loaded.clone())
            }
            _ => None,
        };
        // While the same file is loaded again its old diff stays.
        if previous.is_none() {
            *self.diff.borrow_mut() = DiffState::Loading;
        }
        let this = self.clone();
        spawn(async move {
            let repository = this.repository();
            let result = blocking(move || {
                let (diff, seen) = match base {
                    Some(base) => repository.review_diff(&base, &change, since_review, MAX_DIFF_BYTES)?,
                    None => (repository.diff(&change, staged, 3, MAX_DIFF_BYTES)?, None),
                };
                let document = Document::new(diff.unwrap_or_default());
                // The diff is of the file on disk, not of a staged or deleted version.
                let on_disk = document.is_binary && !staged && change.unstaged != Some(ChangeKind::Deleted);
                let file = repository.path().join(&change.path);
                let size = on_disk.then(|| regular_file_size(&file)).flatten();
                let image = Some(file).filter(|file| size.is_some_and(|size| size < MAX_IMAGE_BYTES) && is_image(file));
                Ok::<_, GitError>((document, size, image, seen))
            });
            let result = result.await;
            if this.diff_request.get() != request {
                return;
            }
            *this.diff.borrow_mut() = match result {
                Ok((document, size, image, seen)) => match previous {
                    // Nothing changed: the selected text and the position are kept.
                    Some(previous)
                        if *previous.document == document && previous.size == size && previous.seen == seen =>
                    {
                        DiffState::Loaded(previous)
                    }
                    previous => DiffState::Loaded(Rc::new(LoadedDiff {
                        item,
                        document: Arc::new(document),
                        size,
                        image,
                        selection: Cell::default(),
                        show_all: Cell::new(previous.is_some_and(|previous| previous.show_all.get())),
                        is_review,
                        since_review,
                        seen,
                    })),
                },
                Err(error) => DiffState::Error(error.to_string()),
            };
            this.changed();
        });
    }

    fn load_conflict(self: &Rc<Self>, path: String, request: u64) {
        let known = self.conflicts.borrow().get(&path).cloned();
        *self.diff.borrow_mut() = known.clone().map_or(DiffState::Loading, DiffState::Conflict);
        let this = self.clone();
        spawn(async move {
            let file = this.path.join(&path);
            // Text that is not UTF-8 is resolved as a whole: it could not be written back as it was.
            let text = blocking(move || read_regular_file(&file).and_then(|data| String::from_utf8(data).ok())).await;
            if this.diff_request.get() != request {
                return;
            }
            let is_same = known.as_ref().is_some_and(|known| Some(&known.original) == text.as_ref());
            let conflict = if is_same {
                known.clone()
            } else {
                text.and_then(|text| Conflict::new(text, this.is_rebase())).map(Rc::new)
            };
            if let (Some(app), true) = (this.app(), !is_same && known.is_some_and(|known| known.chosen() > 0)) {
                let message = app.text(|strings| strings.invoke_changed_on_disk(visible(file_name(&path)).into()));
                app.toast(ToastStyle::Warning, message, None, None);
            }
            match &conflict {
                Some(conflict) => drop(this.conflicts.borrow_mut().insert(path, conflict.clone())),
                None => drop(this.conflicts.borrow_mut().remove(&path)),
            }
            *this.diff.borrow_mut() = conflict.map_or(DiffState::WholeConflict, DiffState::Conflict);
            this.changed();
        });
        self.changed();
    }

    pub fn open_conflict(&self) -> Option<Rc<Conflict>> {
        match &*self.diff.borrow() {
            DiffState::Conflict(conflict) => Some(conflict.clone()),
            _ => None,
        }
    }

    pub fn loaded_diff(&self) -> Option<Rc<LoadedDiff>> {
        match &*self.diff.borrow() {
            DiffState::Loaded(loaded) => Some(loaded.clone()),
            _ => None,
        }
    }

    // MARK: Operations

    /// Runs an operation that writes after the previous ones, and refreshes when it ends.
    pub async fn serialized<T: Send + 'static>(
        self: &Rc<Self>, activity: Activity, work: impl FnOnce(&Repository) -> Result<T, GitError> + Send + 'static,
    ) -> Result<T, GitError> {
        self.cancellable(CancelToken::new(), activity, work).await
    }

    /// Like `serialized`. If `cancel` was cancelled while it waited for its turn, nothing is run.
    pub async fn cancellable<T: Send + 'static>(
        self: &Rc<Self>, cancel: CancelToken, activity: Activity,
        work: impl FnOnce(&Repository) -> Result<T, GitError> + Send + 'static,
    ) -> Result<T, GitError> {
        let turn = self.operations.enter().await;
        if let Some(app) = self.app() {
            app.environment_ready().await;
        }
        *self.cancel.borrow_mut() = Some(cancel.clone());
        self.activity.set(activity);
        self.changed();
        let repository = self.repository().with_cancel(cancel);
        let result = blocking(move || work(&repository)).await;
        *self.cancel.borrow_mut() = None;
        // Busy until its result is known: a commit right after staging would not know what is staged.
        self.refresh_now().await;
        self.activity.set(Activity::None);
        self.operation_end.set(Some(Instant::now()));
        self.changed();
        drop(turn);
        result
    }

    /// Stops the running operation: git and everything it started, hooks included.
    pub fn stop(&self) {
        if let Some(cancel) = &*self.cancel.borrow() {
            cancel.cancel();
        }
    }

    /// Like `serialized`, but shows the error, if any. `None` if it did not succeed.
    pub async fn perform<T: Send + 'static>(
        self: &Rc<Self>, activity: Activity, work: impl FnOnce(&Repository) -> Result<T, GitError> + Send + 'static,
    ) -> Option<T> {
        let result = self.serialized(activity, work).await;
        result.map_err(|error| self.report(&error)).ok()
    }

    pub fn report(&self, error: &GitError) {
        if error.is_cancelled() {
            return;
        }
        if let Some(app) = self.app() {
            let message = error.to_string();
            let details = error.details();
            // Without a better explanation the message is git's own text: the toast shows its first lines.
            let short: String = message.lines().take(3).collect::<Vec<_>>().join("\n");
            app.toast(
                ToastStyle::Error,
                format!("{}: {short}", self.name),
                Some(details).filter(|text| *text != short),
                None,
            );
        }
    }

    fn succeed(&self, message: impl FnOnce(Strings) -> slint::SharedString) {
        if let Some(app) = self.app() {
            app.toast(ToastStyle::Success, app.text(message), None, None);
        }
    }

    /// Stages files. Those with conflicts are left out: staging one marks it as resolved, markers included.
    pub async fn stage(self: &Rc<Self>, paths: Vec<String>) {
        let status = self.status();
        let conflicted: HashSet<&str> = status.conflicted().map(|change| change.path.as_str()).collect();
        let paths: Vec<String> = paths.into_iter().filter(|path| !conflicted.contains(path.as_str())).collect();
        if !paths.is_empty() {
            let work =
                move |repository: &Repository| repository.stage(&paths.iter().map(String::as_str).collect::<Vec<_>>());
            self.perform(Activity::Staging, work).await;
        }
    }

    pub async fn unstage(self: &Rc<Self>, paths: Vec<String>) {
        let changes: Vec<FileChange> =
            self.status().staged().filter(|change| paths.contains(&change.path)).cloned().collect();
        if !changes.is_empty() {
            self.perform(Activity::Unstaging, move |repository| repository.unstage(&changes)).await;
        }
    }

    /// Stages what is not staged and unstages what is. Conflicts are left alone.
    pub async fn toggle(self: &Rc<Self>, items: Vec<Item>) {
        let (staged, unstaged): (Vec<Item>, Vec<Item>) = items.into_iter().partition(|item| item.staged);
        let paths = |items: Vec<Item>| items.into_iter().map(|item| item.path).collect();
        self.stage(paths(unstaged)).await;
        self.unstage(paths(staged)).await;
    }

    /// Stages everything. With conflicts only the other files are staged: `git add --all` would mark every conflict as
    /// resolved with its markers inside.
    pub async fn stage_all(self: &Rc<Self>) {
        let status = self.status();
        if status.conflicted().next().is_some() {
            let (nested, files): (Vec<&FileChange>, Vec<&FileChange>) =
                status.unstaged().partition(|change| change.is_directory());
            let paths = |changes: Vec<&FileChange>| changes.into_iter().map(|change| change.path.clone()).collect();
            let nested: Vec<String> = paths(nested);
            self.stage(paths(files)).await;
            self.report_nested(&nested);
        } else if let Some(left_out) = self.perform(Activity::Staging, Repository::stage_all).await {
            self.report_nested(&left_out);
        }
    }

    pub async fn unstage_all(self: &Rc<Self>) {
        self.perform(Activity::Unstaging, Repository::unstage_all).await;
    }

    /// Nested repositories (e.g. an agent's clone inside the project) are never added.
    fn report_nested(&self, paths: &[String]) {
        if !paths.is_empty()
            && let Some(app) = self.app()
        {
            let message = app.text(|strings| strings.invoke_nested_left_out(paths.len() as i32));
            app.toast(ToastStyle::Info, message, Some(paths.join("\n")), None);
        }
    }

    /// Dates and sizes, to know whether files changed.
    async fn stamps(&self, changes: &[FileChange]) -> Vec<Option<(SystemTime, u64)>> {
        let files: Vec<PathBuf> = changes.iter().map(|change| self.path.join(&change.path)).collect();
        let stamp = |file: PathBuf| {
            let data = fs::symlink_metadata(file).ok()?;
            Some((data.modified().ok()?, data.len()))
        };
        blocking(move || files.into_iter().map(stamp).collect()).await
    }

    /// Discards the unstaged changes of `changes`, after asking.
    pub async fn discard(self: &Rc<Self>, changes: Vec<FileChange>) {
        let Some(app) = self.app() else { return };
        let title = app.text(|strings| match changes.as_slice() {
            [change] => strings.invoke_discard_one(visible(change.file_name()).into()),
            changes => strings.invoke_discard_several(changes.len() as i32),
        });
        let has_new = changes.iter().any(|change| change.unstaged == Some(ChangeKind::Untracked));
        let question = Question {
            title,
            message: app.text(|strings| strings.invoke_discard_message(has_new)),
            details: app.not_saved(&self.too_big_to_save(&changes).await),
            confirm: app.text(|strings| strings.invoke_discard()),
            destructive: true,
            ..Default::default()
        };
        if changes.is_empty() {
            return;
        }
        let seen = self.stamps(&changes).await;
        if !app.confirm(question).await {
            return;
        }
        // Someone else's work that the user has not seen could not be recovered.
        if self.stamps(&changes).await != seen {
            app.toast(ToastStyle::Warning, app.text(|strings| strings.invoke_not_discarded()), None, None);
            self.refresh(true);
            return;
        }
        let discarded = self.perform(Activity::Discarding, move |repository| repository.discard_saving(&changes));
        if let Some(Some(point)) = discarded.await {
            let undo = self.undo_with(&app, point);
            app.toast(ToastStyle::Success, app.text(|strings| strings.invoke_discarded()), None, Some(undo));
        }
    }

    /// Commits what is staged; with nothing staged, stages everything first (nested repositories excepted). Pushing to
    /// a protected branch asks before committing.
    pub async fn commit(self: &Rc<Self>, and_push: bool) {
        if !(if and_push { self.can_commit_and_push() } else { self.can_commit() }) {
            return;
        }
        // Set before anything is awaited, against double submission.
        self.is_committing.set(true);
        self.changed();
        let seen = self.status();
        if !and_push || self.confirm_protected_push().await {
            self.commit_confirmed(seen, and_push).await;
        }
        self.is_committing.set(false);
        self.changed();
    }

    /// Commits, and pushes, what the user saw.
    async fn commit_confirmed(self: &Rc<Self>, seen: Rc<RepoStatus>, and_push: bool) {
        let message = self.message.borrow().clone();
        let (text, seen) = (message.clone(), (*seen).clone());
        let push = seen.head.branch.clone().filter(|_| and_push);
        let committed = self.perform(Activity::Committing, move |repository| repository.commit_seen(&text, &seen));
        let Some(left_out) = committed.await else { return };
        self.report_nested(&left_out);
        if let Some(app) = self.app() {
            app.update_settings(|settings| settings.remember_message(&message));
        }
        // Text typed while the hooks ran is kept.
        if *self.message.borrow() == message {
            self.message.borrow_mut().clear();
        }
        match push {
            Some(branch) => self.push_branch(branch).await,
            None => self.succeed(|strings| strings.invoke_committed()),
        }
    }

    /// `false` if the current branch is protected and the user chose not to push to it.
    async fn confirm_protected_push(&self) -> bool {
        let (Some(app), Some(branch)) = (self.app(), self.head().branch) else { return false };
        if !self.is_on_protected_branch() {
            return true;
        }
        let question = Question {
            title: app.text(|strings| strings.invoke_push_protected(visible(&branch).into())),
            message: app.text(|strings| strings.invoke_push_protected_message(visible(&branch).into())),
            confirm: app.text(|strings| strings.invoke_push()),
            ..Default::default()
        };
        app.confirm(question).await
    }

    /// Pushes the current branch, or publishes it. A protected branch asks first.
    pub async fn push(self: &Rc<Self>) {
        let Some(branch) = self.head().branch.filter(|_| self.can_push()) else { return };
        if self.confirm_protected_push().await && self.can_push() {
            self.push_branch(branch).await;
        }
    }

    async fn push_branch(self: &Rc<Self>, branch: String) {
        let publishes = self.push_publishes();
        let activity = if publishes { Activity::Publishing } else { Activity::Pushing };
        let pushed = branch.clone();
        if self.perform(activity, move |repository| repository.push_branch(&pushed)).await.is_none() {
            return;
        }
        let (true, Some(app)) = (publishes, self.app()) else {
            self.succeed(|strings| strings.invoke_push_complete());
            return;
        };
        self.load_remote(true).await;
        let message = app.text(|strings| strings.invoke_branch_published(visible(&branch).into()));
        let is_protected = app.settings.borrow().is_protected(&branch);
        let action = self
            .pull_request_url_for(&branch)
            .filter(|_| !is_protected)
            .map(|address| (app.text(|strings| strings.invoke_create_pull_request()), ToastAction::Open(address)));
        app.toast(ToastStyle::Success, message, None, action);
    }

    pub async fn pull(self: &Rc<Self>) {
        if self.can_pull() && self.perform(Activity::Pulling, Repository::pull).await.is_some() {
            self.succeed(|strings| strings.invoke_pull_complete());
        }
    }

    pub async fn fetch(self: &Rc<Self>) {
        if self.perform(Activity::Fetching, Repository::fetch).await.is_some() {
            self.succeed(|strings| strings.invoke_fetch_complete());
        }
        if self.is_selected() {
            self.load_remote(true).await;
        }
    }

    /// Fetch as part of many: `false` if it failed, without a message.
    pub async fn fetch_quietly(self: &Rc<Self>) -> bool {
        self.serialized(Activity::Fetching, Repository::fetch).await.is_ok()
    }

    /// Switches to a branch. A remote one gets its local branch.
    pub async fn checkout(self: &Rc<Self>, branch: Branch) {
        let name = visible(branch.local_name()).into();
        if self.perform(Activity::Switching, move |repository| repository.checkout(&branch)).await.is_some() {
            self.succeed(|strings| strings.invoke_switched(name));
        }
    }

    /// Creates a branch from `start`, or from the current commit, and switches to it.
    pub async fn create_branch(self: &Rc<Self>, name: String, start: Option<String>) {
        let created = name.as_str().into();
        let work = move |repository: &Repository| repository.create_branch(&name, start.as_deref());
        if self.perform(Activity::CreatingBranch, work).await.is_some() {
            self.succeed(|strings| strings.invoke_branch_created(created));
        }
    }

    /// Merges a branch into the current one. With conflicts, the first file that has them is selected.
    pub async fn merge(self: &Rc<Self>, branch: String, fetch_first: bool) {
        let Some(app) = self.app() else { return };
        let name = branch.as_str().into();
        let result = self.perform(Activity::Merging, move |repository| {
            if fetch_first {
                repository.fetch()?;
            }
            repository.merge(&branch)
        });
        let (style, message) = match result.await {
            None => return,
            Some(MergeResult::UpToDate) => (ToastStyle::Info, app.text(|strings| strings.invoke_already_merged(name))),
            Some(MergeResult::Merged) => (ToastStyle::Success, app.text(|strings| strings.invoke_merged(name))),
            Some(MergeResult::Conflicts(files)) => {
                if let Some(path) = files.first() {
                    self.select(Item { path: path.clone(), staged: false }, false, false);
                }
                (ToastStyle::Warning, app.text(|strings| strings.invoke_conflicts(files.len() as i32)))
            }
        };
        app.toast(style, message, None, None);
    }

    /// Keeps a whole version of the file: the user's (`mine`) or the other one. See `Conflict::is_rebase`.
    pub async fn resolve(self: &Rc<Self>, path: String, mine: bool) {
        let side = if mine == self.is_rebase() { ConflictSide::Theirs } else { ConflictSide::Ours };
        self.perform(Activity::Resolving, move |repository| repository.resolve(&path, side)).await;
    }

    /// Writes the chosen versions and marks the file as resolved. If it changed on disk since it was read nothing is
    /// written: it is read again for the user to check the choices.
    pub async fn save_conflict(self: &Rc<Self>) {
        let (Some(conflict), Some((change, _))) = (self.open_conflict(), self.selected_change()) else { return };
        let Some(text) = conflict.resolved().filter(|_| !self.is_busy()) else { return };
        let (path, file, original) = (change.path.clone(), self.path.join(&change.path), conflict.original.clone());
        let saved = self.perform(Activity::Resolving, move |repository| {
            if read_regular_file(&file).as_deref() != Some(original.as_bytes()) {
                return Ok(Ok(false));
            }
            // In place, so an executable script is still executable.
            if let Err(error) = fs::write(&file, text) {
                return Ok(Err(error.to_string()));
            }
            repository.stage(&[&path])?;
            Ok(Ok(true))
        });
        match saved.await {
            Some(Ok(false)) => self.load_diff(),
            Some(Err(error)) => {
                if let Some(app) = self.app() {
                    app.toast(ToastStyle::Error, format!("{}: {error}", change.path), None, None);
                }
            }
            _ => {}
        }
    }

    /// Marks a conflict as resolved. If the file still has markers, asks first.
    pub async fn mark_resolved(self: &Rc<Self>, path: String) {
        let Some(app) = self.app() else { return };
        let file = self.path.join(&path);
        let has_markers = blocking(move || {
            read_regular_file(&file).is_some_and(|data| has_conflict_markers(&String::from_utf8_lossy(&data)))
        });
        if has_markers.await {
            let question = Question {
                title: app.text(|strings| strings.invoke_still_has_markers()),
                message: app.text(|strings| strings.invoke_still_has_markers_message()),
                confirm: app.text(|strings| strings.invoke_mark_anyway()),
                destructive: true,
                ..Default::default()
            };
            if !app.confirm(question).await {
                return;
            }
        }
        self.perform(Activity::Resolving, move |repository| repository.stage(&[&path])).await;
    }

    pub async fn abort(self: &Rc<Self>) {
        let Some(app) = self.app() else { return };
        let question = Question {
            title: app.text(|strings| strings.invoke_abort_question()),
            message: app.text(|strings| strings.invoke_abort_message()),
            details: app.not_saved(&self.too_big_to_save(&self.status().changes).await),
            confirm: app.text(|strings| strings.invoke_abort()),
            destructive: true,
            ..Default::default()
        };
        let asked = self.operation.get();
        // If it ended meanwhile there may be another one.
        if app.confirm(question).await
            && self.operation.get() == asked
            && self.perform(Activity::Aborting, Repository::abort_saving).await.is_some()
        {
            self.succeed(|strings| strings.invoke_aborted());
        }
    }

    pub async fn continue_operation(self: &Rc<Self>) {
        if self.perform(Activity::Continuing, Repository::continue_operation).await.is_some() {
            self.succeed(|strings| strings.invoke_done());
        }
    }

    // MARK: Commit message

    pub fn set_message(&self, message: String) {
        *self.message.borrow_mut() = message;
        self.history_index.set(None);
        self.changed();
    }

    /// The arrows go through the recent messages when the field is empty or shows one of them.
    pub fn browse_history(&self, older: bool) -> bool {
        let Some(app) = self.app() else { return false };
        let history = app.settings.borrow().commit_history.clone();
        let index = self.history_index.get();
        if history.is_empty() || (index.is_none() && (!older || !self.message.borrow().is_empty())) {
            return false;
        }
        let next = match (index, older) {
            (None, _) => Some(0),
            (Some(index), true) => Some((index + 1).min(history.len() - 1)),
            (Some(index), false) => index.checked_sub(1),
        };
        self.set_message(next.and_then(|index| history.get(index).cloned()).unwrap_or_default());
        self.history_index.set(next);
        true
    }
}

/// The folder of a repository path, or `""` for the root.
pub fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// `None` for links, which may lead out of the repository, and for pipes, which never end.
fn regular_file_size(file: &Path) -> Option<u64> {
    fs::symlink_metadata(file).ok().filter(|data| data.is_file()).map(|data| data.len())
}

fn read_regular_file(file: &Path) -> Option<Vec<u8>> {
    regular_file_size(file).and_then(|_| fs::read(file).ok())
}

/// Not SVG, which can load other files.
fn is_image(file: &Path) -> bool {
    let extension = file.extension().and_then(|extension| extension.to_str()).unwrap_or_default().to_lowercase();
    ["png", "jpg", "jpeg"].contains(&extension.as_str())
}
