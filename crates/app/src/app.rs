//! Global state: the repositories, the selection, the preferences and the messages.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use giteneitor_core::{
    Changes, Environment, FileChange, FolderWatcher, GitRunner, RepoWatcher, RestorePoint, fuzzy_filter,
    load_shell_environment, scan_roots,
};
use slint::{ComponentHandle, SharedString};

use crate::agents::connect::{self, Connection};
use crate::agents::{Agent, Session, State, Store};
use crate::branches::Panel;
use crate::github::RELEASES;
use crate::group::Group;
use crate::openers;
use crate::palette::Palette;
use crate::repo::{Item, RepoModel};
use crate::restore::Points;
use crate::settings::{self, CODE_FONT_SIZE, Cache, CachedRepo, Layout, Settings, Storage};
use crate::tasks::{Queue, Signal, blocking, for_each, sleep, spawn};
use crate::tray::TrayIcon;
use crate::ui::{Action, Activity, BranchPurpose, FileAction, MainWindow, SidebarAction, Strings, ToastStyle};
use crate::view::View;

/// How deep repositories are looked for.
const SCAN_DEPTH: usize = 3;
/// git processes at the same time when everything is refreshed.
pub const PARALLEL: usize = 4;

/// What the button of a message does.
#[derive(Clone)]
pub enum ToastAction {
    /// Opens an address.
    Open(String),
    /// Puts files back in a repository.
    Restore(PathBuf, Box<RestorePoint>),
}

/// A short message over the window. It goes away by itself unless the pointer is over it.
pub struct Toast {
    pub id: i32,
    pub style: ToastStyle,
    pub message: SharedString,
    pub details: Option<String>,
    /// A button's title and what it does.
    pub action: Option<(SharedString, ToastAction)>,
    /// Restarted while the pointer is over it.
    expires: Cell<Option<Instant>>,
}

/// A question or a long text over the window.
#[derive(Clone, Default)]
pub struct Question {
    pub title: SharedString,
    pub message: SharedString,
    pub details: SharedString,
    pub confirm: SharedString,
    pub destructive: bool,
    pub alternative: SharedString,
}

pub struct OpenQuestion {
    pub question: Question,
    answer: Cell<i32>,
    answered: Rc<Signal>,
}

pub struct App {
    pub window: slint::Weak<MainWindow>,
    pub view: View,
    pub settings: RefCell<Settings>,
    pub repos: RefCell<Vec<Rc<RepoModel>>>,
    pub selected: RefCell<Option<PathBuf>>,
    /// The group on screen. Then there is no selected repository.
    pub group: RefCell<Option<Rc<Group>>>,
    /// The last group where something is being done, on screen or not.
    pub running_group: RefCell<Option<Rc<Group>>>,
    pub filter: RefCell<String>,
    pub toasts: RefCell<Vec<Toast>>,
    pub question: RefCell<Option<Rc<OpenQuestion>>>,
    /// The panel to choose a branch, when it is open.
    pub branches: RefCell<Option<Panel>>,
    pub palette: RefCell<Option<Palette>>,
    /// The restore points of a repository, when they are open.
    pub points: RefCell<Option<Points>>,
    pub tray: RefCell<Option<TrayIcon>>,
    pub is_scanning: Cell<bool>,
    pub editor: RefCell<Option<openers::App>>,
    pub terminal: RefCell<Option<openers::App>>,
    /// What the agents and the app tell each other.
    pub agents: Store,
    sessions: RefCell<Vec<Session>>,
    /// The turns that ended and the user has already attended to: when each session's did.
    seen_sessions: RefCell<HashMap<String, u64>>,
    agents_watcher: RefCell<Option<FolderWatcher>>,
    reads_agents: Cell<bool>,
    /// The work that nobody is waiting for.
    pub background: Rc<Queue>,
    pub connections: RefCell<HashMap<Agent, Connection>>,
    pub versions_asked: Cell<u64>,
    pub newest_version: RefCell<String>,

    /// `None` in diagnostic mode: nothing is read or written.
    storage: Option<Storage>,
    /// Files are written one after the other.
    writing: Arc<Mutex<()>>,
    layout: RefCell<Layout>,
    runner: RefCell<GitRunner>,
    environment: RefCell<Option<Environment>>,
    /// The shell's environment is being read and there is none stored: operations wait for it.
    waits_for_environment: Cell<bool>,
    environment_loaded: Rc<Signal>,
    watcher: RefCell<Option<Arc<RepoWatcher>>>,
    /// Counts the scans: when several overlap only the last one applies its result.
    scan_count: Cell<u64>,
    watch_count: Cell<u64>,
    last_scan: Cell<Option<Instant>>,
    last_refresh: Cell<Option<Instant>>,
    /// The app is in front. In the background file events only mark repositories as stale.
    is_active: Cell<bool>,
    render_pending: Cell<bool>,
    next_toast: Cell<i32>,
    fetch_timer: slint::Timer,
    save_timer: slint::Timer,
}

thread_local! {
    /// For what arrives from other threads.
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// The system wants to end the app. `false` if git is writing somewhere: then the user is asked.
#[cfg(target_os = "macos")]
pub fn may_end() -> bool {
    let Some(app) = APP.with(|slot| slot.borrow().clone()) else { return true };
    if app.is_busy() {
        app.show_window();
        app.quit();
        return false;
    }
    app.save_now();
    true
}

impl App {
    /// With a `root` it shows only the repositories in that folder, and neither reads nor writes the user's preferences.
    pub fn start(window: &MainWindow, root: Option<String>, agents: Store) -> Rc<Self> {
        let storage = root.is_none().then(Storage::standard);
        let settings = match (&storage, root) {
            (Some(storage), _) => Settings::load(&storage.settings),
            (None, root) => Settings { root_folders: root.into_iter().collect(), ..Default::default() },
        };
        let layout: Layout = storage.as_ref().map(|storage| settings::read(&storage.layout)).unwrap_or_default();
        let cache: Cache = storage.as_ref().map(|storage| settings::read(&storage.cache)).unwrap_or_default();
        let environment = cache.environment();
        let mut complete = Environment::current();
        for (name, value) in environment.iter().flat_map(Environment::iter) {
            complete.set(name, value);
        }

        let app = Rc::new(Self {
            window: window.as_weak(),
            view: View::new(window),
            editor: RefCell::new(openers::editor(&settings)),
            terminal: RefCell::new(openers::terminal(&settings)),
            settings: RefCell::new(settings),
            repos: RefCell::default(),
            selected: RefCell::default(),
            group: RefCell::default(),
            running_group: RefCell::default(),
            filter: RefCell::default(),
            toasts: RefCell::default(),
            question: RefCell::default(),
            branches: RefCell::default(),
            palette: RefCell::default(),
            points: RefCell::default(),
            agents,
            sessions: RefCell::default(),
            seen_sessions: RefCell::new(cache.seen_sessions.clone()),
            agents_watcher: RefCell::default(),
            reads_agents: Cell::default(),
            background: Rc::default(),
            connections: RefCell::default(),
            versions_asked: Cell::new(cache.versions_asked),
            newest_version: RefCell::new(cache.newest_version.clone()),
            tray: RefCell::default(),
            is_scanning: Cell::default(),
            storage,
            writing: Arc::default(),
            layout: RefCell::new(layout),
            runner: RefCell::new(GitRunner::from_environment(complete)),
            waits_for_environment: Cell::new(environment.is_none()),
            environment: RefCell::new(environment),
            environment_loaded: Rc::default(),
            watcher: RefCell::default(),
            scan_count: Cell::default(),
            watch_count: Cell::default(),
            last_scan: Cell::default(),
            last_refresh: Cell::default(),
            is_active: Cell::new(true),
            render_pending: Cell::default(),
            next_toast: Cell::default(),
            fetch_timer: slint::Timer::default(),
            save_timer: slint::Timer::default(),
        });
        APP.with(|slot| *slot.borrow_mut() = Some(app.clone()));
        app.restore(window, cache);
        app.restart_auto_fetch();
        app.changed();
        let starting = app.clone();
        spawn(async move { starting.start_up().await });
        app.follow_agents();
        spawn(app.clone().follow_github());
        app
    }

    /// Draws what was seen last time.
    fn restore(self: &Rc<Self>, window: &MainWindow, cache: Cache) {
        let layout = self.layout.borrow().clone();
        if let (Some(width), Some(height)) = (layout.width, layout.height) {
            window.window().set_size(slint::LogicalSize::new(width.max(860.0), height.max(480.0)));
        }
        if let Some(width) = layout.sidebar_width {
            window.set_sidebar_width(width);
        }
        if let Some(width) = layout.column_width {
            window.set_column_width(width);
        }
        let settings = self.settings.borrow();
        if cache.roots == settings.root_folders && cache.hidden == settings.hidden_repos {
            let runner = self.runner.borrow().clone();
            let repos = cache.repos.into_iter().map(|cached| {
                let repo = RepoModel::new(self, cached.path, cached.group, cached.main, runner.clone());
                *repo.status.borrow_mut() = cached.status.map(Rc::new);
                repo.operation.set(cached.operation);
                repo
            });
            *self.repos.borrow_mut() = repos.collect();
        }
        drop(settings);
        self.restore_selection();
    }

    fn restore_selection(self: &Rc<Self>) {
        let saved = self.layout.borrow().selected.clone();
        if self.selected.borrow().is_none()
            && let Some(path) = saved.filter(|path| self.repo(path).is_some())
        {
            self.select(Some(path));
        }
    }

    /// First what is visible (the selected repository), then the rest, and at the end what is not urgent: looking for
    /// new repositories and reading the shell's environment.
    async fn start_up(self: &Rc<Self>) {
        // Operations are waiting for it: a repository that takes long to read must not hold them.
        let is_urgent = self.waits_for_environment.get();
        if is_urgent {
            let app = self.clone();
            spawn(async move { app.load_environment().await });
        }
        if self.repos.borrow().is_empty() {
            self.scan().await;
            self.restore_selection();
        } else {
            self.watch();
            self.refresh_all().await;
            self.scan().await;
        }
        if !is_urgent {
            sleep(Duration::from_secs(3)).await;
            self.load_environment().await;
        }
    }

    async fn load_environment(self: &Rc<Self>) {
        let environment = blocking(load_shell_environment).await;
        let runner = GitRunner::from_environment(environment.clone());
        for repo in self.repos.borrow().iter() {
            repo.set_runner(runner.clone());
        }
        *self.runner.borrow_mut() = runner;
        *self.environment.borrow_mut() = Some(environment);
        self.waits_for_environment.set(false);
        self.environment_loaded.notify();
        self.save_cache();
    }

    /// Operations wait for the shell's environment, because hooks need its `PATH`. With one stored by the previous
    /// session there is nothing to wait for.
    pub async fn environment_ready(&self) {
        if self.waits_for_environment.get() {
            self.environment_loaded.wait().await;
        }
    }

    // MARK: Drawing

    /// The state changed: draw it once, after everything that is happening now.
    pub fn changed(&self) {
        if self.render_pending.replace(true) {
            return;
        }
        slint::Timer::single_shot(Duration::ZERO, || {
            let app = APP.with(|slot| slot.borrow().clone());
            if let Some(app) = app {
                app.render_pending.set(false);
                app.view.render(&app);
                app.render_tray();
            }
        });
    }

    /// A translated text.
    pub fn text(&self, choose: impl FnOnce(Strings) -> SharedString) -> SharedString {
        self.window.upgrade().map(|window| choose(window.global::<Strings>())).unwrap_or_default()
    }

    // MARK: Repositories

    pub fn repo(&self, path: &Path) -> Option<Rc<RepoModel>> {
        self.repos.borrow().iter().find(|repo| repo.path == path).cloned()
    }

    pub fn selected_repo(&self) -> Option<Rc<RepoModel>> {
        self.repo(self.selected.borrow().as_ref()?)
    }

    pub fn is_selected(&self, path: &Path) -> bool {
        self.selected.borrow().as_deref() == Some(path)
    }

    pub fn is_active(&self) -> bool {
        self.is_active.get()
    }

    pub fn has_storage(&self) -> bool {
        self.storage.is_some()
    }

    pub fn runner(&self) -> GitRunner {
        self.runner.borrow().clone()
    }

    pub fn is_favorite(&self, repo: &RepoModel) -> bool {
        self.settings.borrow().favorites.iter().any(|path| Path::new(path) == repo.path)
    }

    /// The repositories of the sidebar while something is typed in its filter.
    pub fn search(&self) -> Vec<Rc<RepoModel>> {
        let repos = self.repos.borrow();
        let texts = repos
            .iter()
            .map(|repo| (format!("{} {}", repo.name, repo.head().branch.unwrap_or_default()), repo.clone()));
        let found = fuzzy_filter(texts, &self.filter.borrow(), |(text, _)| text);
        found.into_iter().map(|(_, repo)| repo).collect()
    }

    pub fn select(self: &Rc<Self>, path: Option<PathBuf>) {
        if *self.selected.borrow() == path && self.group.borrow().is_none() {
            return;
        }
        self.deselect();
        *self.selected.borrow_mut() = path.clone();
        self.layout.borrow_mut().selected = path;
        self.save_later();
        if let Some(repo) = self.selected_repo() {
            repo.refresh(true);
            spawn(async move {
                repo.load_comments().await;
                repo.load_remote(false).await;
                repo.load_pull_request();
            });
        }
        self.changed();
    }

    /// Leaves what is on screen, and frees the memory that only it needed.
    pub fn deselect(&self) {
        self.close_branches();
        self.close_restore_points();
        if let Some(previous) = self.selected_repo() {
            self.attended(&previous);
            previous.deselected();
        }
        *self.selected.borrow_mut() = None;
        if let Some(group) = self.group.take() {
            for repo in self.repos_in(&group.name) {
                repo.deselected();
            }
        }
    }

    /// Looks for repositories in the root folders.
    pub async fn scan(self: &Rc<Self>) {
        let count = self.scan_count.get() + 1;
        self.scan_count.set(count);
        self.is_scanning.set(true);
        self.last_scan.set(Some(Instant::now()));
        self.changed();
        let roots: Vec<PathBuf> = self.settings.borrow().root_folders.iter().map(PathBuf::from).collect();
        let found = blocking(move || scan_roots(&roots, SCAN_DEPTH)).await;
        // A scan that started before a change (hiding a repository) cannot undo it.
        if self.scan_count.get() != count {
            return;
        }
        self.is_scanning.set(false);
        let hidden: HashSet<PathBuf> = self.settings.borrow().hidden_repos.iter().map(PathBuf::from).collect();
        let runner = self.runner.borrow().clone();
        let repos: Vec<Rc<RepoModel>> = found
            .into_iter()
            .filter(|found| {
                !hidden.contains(&found.path) && !found.main.as_ref().is_some_and(|main| hidden.contains(main))
            })
            .map(|found| match self.repo(&found.path) {
                // The same one: it may have a message being written, or something running.
                Some(repo) => {
                    *repo.group.borrow_mut() = found.group;
                    *repo.main.borrow_mut() = found.main;
                    repo
                }
                None => RepoModel::new(self, found.path, found.group, found.main, runner.clone()),
            })
            .collect();
        let is_same = {
            let old = self.repos.borrow();
            old.len() == repos.len() && old.iter().zip(&repos).all(|(old, new)| Rc::ptr_eq(old, new))
        };
        self.forget_comments(&repos);
        *self.repos.borrow_mut() = repos;
        if self.selected.borrow().is_some() && self.selected_repo().is_none() {
            self.select(None);
        }
        let group = self.group.borrow().as_ref().map(|group| group.name.clone());
        if group.is_some_and(|name| self.repos_in(&name).is_empty()) {
            self.select(None);
        }
        if !is_same || self.watcher.borrow().is_none() {
            self.watch();
        }
        self.changed();
        // Only the new ones: the others are up to date and watched.
        let new = self.repos.borrow().iter().filter(|repo| repo.status.borrow().is_none()).cloned().collect();
        self.refresh_repos(new).await;
        self.save_cache();
    }

    /// A repository's folder disappeared: look for repositories again (once at a time).
    pub fn repository_vanished(self: &Rc<Self>) {
        if !self.is_scanning.get() {
            let app = self.clone();
            spawn(async move { app.scan().await });
        }
    }

    pub async fn refresh_all(self: &Rc<Self>) {
        self.last_refresh.set(Some(Instant::now()));
        let repos = self.repos.borrow().clone();
        self.refresh_repos(repos).await;
    }

    /// The selected one goes first.
    async fn refresh_repos(&self, mut repos: Vec<Rc<RepoModel>>) {
        repos.sort_by_key(|repo| !self.is_selected(&repo.path));
        for_each(repos, PARALLEL, |repo| async move { repo.refresh_now().await }).await;
    }

    /// Back in the app: refresh the visible repository and those that changed meanwhile. Every 10 minutes everything is
    /// checked in case an event was lost, and every 5 minutes new repositories are looked for.
    pub fn set_active(self: &Rc<Self>, active: bool) {
        if self.is_active.replace(active) || !active {
            return;
        }
        if let Some(repo) = self.selected_repo() {
            repo.refresh(true);
        }
        // Without a watcher nobody says what changed.
        let incomplete = self.watcher.borrow().as_ref().map(|watcher| watcher.incomplete());
        for repo in self.repos.borrow().iter() {
            if incomplete.as_ref().is_none_or(|incomplete| incomplete.contains(&repo.path)) {
                repo.refresh(false)
            } else {
                repo.refresh_if_stale()
            }
        }
        let is_older = |last: &Cell<Option<Instant>>, minutes: u64| {
            last.get().is_some_and(|last| last.elapsed() > Duration::from_secs(minutes * 60))
        };
        let (refresh, scan) = (is_older(&self.last_refresh, 10), is_older(&self.last_scan, 5));
        let app = self.clone();
        spawn(async move {
            if refresh {
                app.refresh_all().await;
            }
            if scan {
                app.scan().await;
            }
        });
    }

    // MARK: Watching

    /// Watches the current repositories instead of the previous ones. Starting can take a while on Linux.
    fn watch(self: &Rc<Self>) {
        let count = self.watch_count.get() + 1;
        self.watch_count.set(count);
        let repos: Vec<PathBuf> = self.repos.borrow().iter().map(|repo| repo.path.clone()).collect();
        let ignored: HashMap<PathBuf, Vec<String>> = self
            .repos
            .borrow()
            .iter()
            .filter_map(|repo| Some((repo.path.clone(), repo.ignored.borrow().clone()?)))
            .collect();
        let app = self.clone();
        spawn(async move {
            let watcher = blocking(move || {
                RepoWatcher::start(&repos, &ignored, Duration::from_millis(100), |changes| {
                    slint::invoke_from_event_loop(move || {
                        let app = APP.with(|slot| slot.borrow().clone());
                        if let Some(app) = app {
                            app.files_changed(&changes);
                        }
                    })
                    .ok();
                })
            });
            let watcher = watcher.await;
            if app.watch_count.get() != count {
                return;
            }
            let previous = app.watcher.replace(watcher.ok().map(Arc::new));
            // Stopping waits for the watcher's thread.
            blocking(move || drop(previous)).await;
            // Learned while it was starting.
            for repo in app.repos.borrow().iter() {
                if let Some(ignored) = repo.ignored.borrow().clone() {
                    app.set_ignored(&repo.path, ignored);
                }
            }
        });
    }

    fn files_changed(&self, changes: &Changes) {
        let none = HashSet::new();
        for path in &changes.repos {
            if let Some(repo) = self.repo(path) {
                let folders = changes.folders.get(path).unwrap_or(&none);
                repo.files_changed(changes.working_tree.contains(path), folders, changes.rescan.contains(path));
            }
        }
    }

    pub fn set_ignored(&self, repo: &Path, folders: Vec<String>) {
        if let Some(watcher) = self.watcher.borrow().clone() {
            let repo = repo.to_owned();
            spawn(async move { blocking(move || watcher.set_ignored_directories(&repo, &folders)).await });
        }
    }

    // MARK: Preferences and cache

    pub fn update_settings(self: &Rc<Self>, change: impl FnOnce(&mut Settings)) {
        let old = self.settings.borrow().clone();
        change(&mut self.settings.borrow_mut());
        let new = self.settings.borrow().clone();
        if old == new {
            return;
        }
        if old.root_folders != new.root_folders || old.hidden_repos != new.hidden_repos {
            let app = self.clone();
            spawn(async move { app.scan().await });
        }
        if old.auto_fetch_minutes != new.auto_fetch_minutes {
            self.restart_auto_fetch();
        }
        if old.editor_app_path != new.editor_app_path {
            *self.editor.borrow_mut() = openers::editor(&new);
        }
        if old.terminal_app_path != new.terminal_app_path {
            *self.terminal.borrow_mut() = openers::terminal(&new);
        }
        self.save_later();
        self.changed();
    }

    pub fn update_layout(&self) {
        if let Some(window) = self.window.upgrade() {
            let size = window.window().size().to_logical(window.window().scale_factor());
            let mut layout = self.layout.borrow_mut();
            (layout.width, layout.height) = (Some(size.width), Some(size.height));
            layout.sidebar_width = Some(window.get_sidebar_width());
            layout.column_width = Some(window.get_column_width());
        }
        self.save_later();
    }

    /// Preferences are written a moment after the last change.
    fn save_later(&self) {
        self.save_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(400), || {
            let app = APP.with(|slot| slot.borrow().clone());
            if let Some(app) = app {
                let write = app.settings_writer();
                spawn(async move { blocking(write).await });
            }
        });
    }

    fn settings_writer(&self) -> impl FnOnce() + Send + 'static {
        let (settings, layout) = (self.settings.borrow().clone(), self.layout.borrow().clone());
        let (storage, writing) = (self.storage.clone(), self.writing.clone());
        move || {
            let _writing = writing.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(storage) = storage {
                settings::write(&storage.settings, &settings).ok();
                settings::write(&storage.layout, &layout).ok();
            }
        }
    }

    fn cache_writer(&self) -> impl FnOnce() + Send + 'static {
        let mut cache = Cache::default();
        {
            let settings = self.settings.borrow();
            cache.roots = settings.root_folders.clone();
            cache.hidden = settings.hidden_repos.clone();
        }
        let entry = |repo: &Rc<RepoModel>| CachedRepo {
            path: repo.path.clone(),
            group: repo.group.borrow().clone(),
            main: repo.main.borrow().clone(),
            status: repo
                .status
                .borrow()
                .as_deref()
                .filter(|status| status.changes.len() <= Cache::MAX_CHANGES)
                .cloned(),
            operation: repo.operation.get(),
        };
        cache.repos = self.repos.borrow().iter().map(entry).collect();
        if let Some(environment) = &*self.environment.borrow() {
            cache.set_environment(environment);
        }
        cache.seen_sessions = self.seen_sessions.borrow().clone();
        cache.versions_asked = self.versions_asked.get();
        cache.newest_version = self.newest_version.borrow().clone();
        let (storage, writing) = (self.storage.clone(), self.writing.clone());
        move || {
            let _writing = writing.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(storage) = storage {
                settings::write(&storage.cache, &cache).ok();
            }
        }
    }

    pub fn save_cache(&self) {
        let write = self.cache_writer();
        spawn(async move { blocking(write).await });
    }

    /// Writes everything before the process ends.
    pub fn save_now(&self) {
        self.save_timer.stop();
        self.settings_writer()();
        self.cache_writer()();
    }

    // MARK: Fetching

    fn restart_auto_fetch(self: &Rc<Self>) {
        let minutes = self.settings.borrow().auto_fetch_minutes;
        self.fetch_timer.stop();
        if minutes == 0 {
            return;
        }
        let app = Rc::downgrade(self);
        self.fetch_timer.start(slint::TimerMode::Repeated, Duration::from_secs(u64::from(minutes) * 60), move || {
            if let Some(app) = app.upgrade().filter(|app| app.is_active()) {
                spawn(async move { app.fetch_all(true).await });
            }
        });
    }

    async fn fetch_all(self: &Rc<Self>, quiet: bool) {
        let mut repos = self.repos.borrow().clone();
        // A worktree shares what is fetched with its repository.
        repos.retain(|repo| !repo.needs_permission() && !repo.is_worktree());
        let count = repos.len();
        let failed = Rc::new(RefCell::new(Vec::new()));
        let failures = failed.clone();
        for_each(repos, PARALLEL, move |repo| {
            let failures = failures.clone();
            async move {
                if !repo.fetch_quietly().await {
                    failures.borrow_mut().push(repo.name.clone());
                }
            }
        })
        .await;
        let mut failed = failed.take();
        if quiet || count == 0 {
            return;
        }
        if failed.is_empty() {
            let message = self.text(|strings| strings.invoke_fetched(count as i32));
            self.toast(ToastStyle::Success, message, None, None);
        } else {
            failed.sort();
            let message = self.text(|strings| strings.invoke_fetch_failed(failed.len() as i32));
            self.toast(ToastStyle::Warning, message, Some(failed.join("\n")), None);
        }
    }

    // MARK: Messages

    pub fn toast(
        &self, style: ToastStyle, message: impl Into<SharedString>, details: Option<String>,
        action: Option<(SharedString, ToastAction)>,
    ) {
        let id = self.next_toast.get();
        self.next_toast.set(id + 1);
        let seconds = if style == ToastStyle::Error {
            8
        } else if action.is_some() {
            6
        } else {
            3
        };
        let details = details.filter(|details| !details.is_empty());
        let toast = Toast { id, style, message: message.into(), details, action, expires: Cell::default() };
        {
            let mut toasts = self.toasts.borrow_mut();
            toasts.push(toast);
            if toasts.len() > 3 {
                toasts.remove(0);
            }
        }
        self.expire_toast(id, seconds);
        self.changed();
    }

    fn expire_toast(&self, id: i32, seconds: u64) {
        let delay = Duration::from_secs(seconds);
        let expires = Instant::now() + delay;
        self.with_toast(id, |toast| toast.expires.set(Some(expires)));
        slint::Timer::single_shot(delay, move || {
            let app = APP.with(|slot| slot.borrow().clone());
            // It may have been held, and then expire later.
            if let Some(app) = app
                && app.with_toast(id, |toast| toast.expires.get() == Some(expires)) == Some(true)
            {
                app.close_toast(id);
            }
        });
    }

    fn with_toast<T>(&self, id: i32, read: impl FnOnce(&Toast) -> T) -> Option<T> {
        self.toasts.borrow().iter().find(|toast| toast.id == id).map(read)
    }

    /// While the pointer is over a message it stays; when it leaves, it goes away a few seconds later.
    pub fn hold_toast(&self, id: i32, holding: bool) {
        if holding {
            self.with_toast(id, |toast| toast.expires.set(None));
        } else {
            self.expire_toast(id, 3);
        }
    }

    pub fn close_toast(&self, id: i32) {
        self.toasts.borrow_mut().retain(|toast| toast.id != id);
        self.changed();
    }

    pub fn show_toast_details(self: &Rc<Self>, id: i32) {
        let Some((title, Some(details))) = self.with_toast(id, |toast| (toast.message.clone(), toast.details.clone()))
        else {
            return;
        };
        let app = self.clone();
        spawn(async move {
            app.ask(Question { title, details: details.into(), ..Default::default() }).await;
        });
    }

    pub fn act_on_toast(&self, id: i32) {
        match self.with_toast(id, |toast| toast.action.clone()).flatten() {
            Some((_, ToastAction::Open(address))) => self.open_web(&address),
            Some((_, ToastAction::Restore(path, point))) => {
                if let Some(repo) = self.repo(&path) {
                    spawn(repo.restore(*point));
                }
            }
            None => {}
        }
        self.close_toast(id);
    }

    /// Asks over the window. 0: cancel, 1: confirm, 2: the alternative. Only one question at a time: another one
    /// meanwhile is cancelled.
    pub async fn ask(&self, question: Question) -> i32 {
        if self.question.borrow().is_some() {
            return 0;
        }
        self.close_branches();
        self.close_palette();
        self.close_restore_points();
        let open = Rc::new(OpenQuestion { question, answer: Cell::default(), answered: Rc::default() });
        let answered = open.answered.wait();
        *self.question.borrow_mut() = Some(open.clone());
        self.changed();
        answered.await;
        open.answer.get()
    }

    pub async fn confirm(&self, question: Question) -> bool {
        self.ask(question).await == 1
    }

    pub fn answer(&self, choice: i32) {
        if let Some(open) = self.question.take() {
            open.answer.set(choice);
            open.answered.notify();
            self.changed();
        }
    }

    // MARK: Actions

    fn open_web(&self, address: &str) {
        self.report_opening(openers::open_web(address), address);
    }

    fn report_opening(&self, result: io::Result<()>, name: &str) {
        if result.is_err() {
            let message = self.text(|strings| strings.invoke_could_not_open(name.into()));
            self.toast(ToastStyle::Error, message, None, None);
        }
    }

    fn open_in_editor(&self, path: &Path) {
        let editor = self.editor.borrow();
        if editor.is_none() && !openers::HAS_TEXT_EDITOR && !path.is_dir() {
            let message = self.text(|strings| strings.invoke_no_editor());
            self.toast(ToastStyle::Warning, message, None, None);
            return;
        }
        let name = editor.as_ref().map_or_else(|| path.display().to_string(), |editor| editor.name.clone());
        self.report_opening(openers::open_in_editor(editor.as_ref(), path), &name);
    }

    fn open_in_terminal(&self, path: &Path) {
        let terminal = self.terminal.borrow();
        let name = terminal.as_ref().map_or("Terminal", |terminal| &terminal.name);
        self.report_opening(openers::open_in_terminal(terminal.as_ref(), path), name);
    }

    fn show_in_files(&self, path: &Path) {
        self.report_opening(openers::show_in_files(path), &path.display().to_string());
    }

    async fn open_repo_web(&self, repo: &Rc<RepoModel>) {
        repo.load_remote(false).await;
        let web = repo.web.borrow().clone();
        match web {
            Some(address) => self.open_web(&address),
            None => {
                let message = self.text(|strings| strings.invoke_no_web_page(repo.name.as_str().into()));
                self.toast(ToastStyle::Info, message, None, None);
            }
        }
    }

    pub fn run(self: &Rc<Self>, action: Action) {
        // Behind a question nothing can be done, not even with the keyboard.
        if self.question.borrow().is_some() && action != Action::Quit {
            return;
        }
        let app = self.clone();
        match action {
            Action::FetchAll => spawn(async move { app.fetch_all(false).await }),
            Action::AddFolder => spawn(async move { app.add_folder().await }),
            // The same keys close it.
            Action::Palette if self.palette.borrow().is_some() => self.close_palette(),
            Action::Palette => self.open_palette(),
            Action::Scan => spawn(async move { app.scan().await }),
            Action::OpenRelease => self.open_web(RELEASES),
            Action::BiggerText => self.change_code_size(Some(1.0)),
            Action::SmallerText => self.change_code_size(Some(-1.0)),
            Action::ActualSize => self.change_code_size(None),
            Action::CloseWindow => self.close_window(),
            Action::Quit => self.quit(),
            _ => match self.selected_repo() {
                Some(repo) => self.run_on(repo, action),
                None if action == Action::Refresh => spawn(async move { app.refresh_all().await }),
                None => {}
            },
        }
    }

    fn run_on(self: &Rc<Self>, repo: Rc<RepoModel>, action: Action) {
        let app = self.clone();
        match action {
            Action::Refresh => repo.refresh(true),
            Action::Stop => repo.stop(),
            Action::OpenEditor => self.open_in_editor(&repo.path),
            Action::OpenTerminal => self.open_in_terminal(&repo.path),
            Action::ShowInFiles => self.show_in_files(&repo.path),
            Action::OpenWeb => spawn(async move { app.open_repo_web(&repo).await }),
            Action::AllowPrograms => repo.allow_programs(),
            Action::CreatePullRequest => {
                if let Some(address) = repo.pull_request_url() {
                    self.open_web(&address);
                }
            }
            Action::OpenPullRequest => {
                let address = repo.pull_request.borrow().as_ref().map(|found| found.url.clone());
                if let Some(address) = address {
                    self.open_web(&address);
                }
            }
            Action::ReviewBranch if repo.can_review() => repo.set_reviewing(!repo.reviewing.get()),
            Action::RestorePoints if !repo.needs_permission() => self.open_restore_points(repo),
            Action::SwitchBranch => self.open_branches(repo, BranchPurpose::Switch),
            // The rest write in the repository, one at a time.
            _ if repo.is_busy() => {}
            Action::MergeBranch if repo.can_merge() => self.open_branches(repo, BranchPurpose::Merge),
            Action::NewWorktree if repo.head().commit.is_some() => self.open_branches(repo, BranchPurpose::Worktree),
            Action::RemoveWorktree => spawn(app.remove_worktree(repo)),
            Action::Commit => spawn(async move { repo.commit(false).await }),
            Action::CommitAndPush => spawn(async move { repo.commit(true).await }),
            Action::Fetch => spawn(async move { repo.fetch().await }),
            Action::Pull => spawn(async move { repo.pull().await }),
            Action::Push => spawn(async move { repo.push().await }),
            Action::StageAll => spawn(async move { repo.stage_all().await }),
            Action::UnstageAll => spawn(async move { repo.unstage_all().await }),
            Action::AbortOperation => spawn(async move { repo.abort().await }),
            Action::ContinueOperation => spawn(async move { repo.continue_operation().await }),
            _ => {}
        }
    }

    pub fn run_in_sidebar(self: &Rc<Self>, path: &Path, action: SidebarAction) {
        let Some(repo) = self.repo(path) else { return };
        let app = self.clone();
        match action {
            SidebarAction::ToggleFavorite => {
                let text = path.to_string_lossy().into_owned();
                let is_favorite = self.is_favorite(&repo);
                self.update_settings(|settings| {
                    settings.favorites.retain(|other| *other != text);
                    if !is_favorite {
                        settings.favorites.push(text);
                    }
                });
            }
            SidebarAction::Fetch => spawn(async move { repo.fetch().await }),
            SidebarAction::Pull => spawn(async move { repo.pull().await }),
            SidebarAction::OpenEditor => self.open_in_editor(path),
            SidebarAction::OpenTerminal => self.open_in_terminal(path),
            SidebarAction::ShowInFiles => self.show_in_files(path),
            SidebarAction::OpenWeb => spawn(async move { app.open_repo_web(&repo).await }),
            SidebarAction::NewWorktree => {
                self.select(Some(path.to_owned()));
                self.run(Action::NewWorktree);
            }
            SidebarAction::RemoveWorktree => spawn(app.remove_worktree(repo)),
            SidebarAction::Hide => {
                let text = path.to_string_lossy().into_owned();
                self.update_settings(|settings| {
                    settings.favorites.retain(|other| *other != text);
                    settings.hidden_repos.push(text);
                });
                if self.is_selected(path) {
                    self.select(None);
                }
            }
        }
    }

    pub fn run_on_files(self: &Rc<Self>, action: FileAction) {
        let Some(repo) = self.selected_repo() else { return };
        let selected = if repo.reviewing.get() {
            // Of the whole branch only one file is selected, and part of it may be committed.
            if !matches!(action, FileAction::OpenEditor | FileAction::ShowInFiles | FileAction::CopyPaths) {
                return;
            }
            repo.shown_change().into_iter().collect()
        } else {
            repo.selected_changes()
        };
        let paths = |staged: bool| -> Vec<String> {
            selected
                .iter()
                .filter(|(_, is_staged)| *is_staged == staged)
                .map(|(change, _)| change.path.clone())
                .collect()
        };
        let conflict = match selected.as_slice() {
            [(change, _)] if change.is_conflicted() => Some(change.path.clone()),
            _ => None,
        };
        let file = selected.first().map(|(change, _)| repo.path.join(&change.path));
        match (action, conflict, file) {
            (FileAction::Toggle, ..) => {
                let items = repo.selected.borrow().items.clone();
                self.toggle_files(&repo, items);
            }
            (FileAction::Stage, ..) => {
                let paths = paths(false);
                spawn(async move { repo.stage(paths).await });
            }
            (FileAction::Unstage, ..) => {
                let paths = paths(true);
                spawn(async move { repo.unstage(paths).await });
            }
            (FileAction::Discard, ..) => {
                let discardable = |(change, staged): &(FileChange, bool)| !staged && !change.is_conflicted();
                let changes = selected.into_iter().filter(discardable).map(|(change, _)| change).collect();
                spawn(async move { repo.discard(changes).await });
            }
            (FileAction::UseMine, Some(path), _) => spawn(async move { repo.resolve(path, true).await }),
            (FileAction::UseIncoming, Some(path), _) => spawn(async move { repo.resolve(path, false).await }),
            (FileAction::MarkResolved, Some(path), _) => spawn(async move { repo.mark_resolved(path).await }),
            (FileAction::OpenEditor, _, Some(file)) => self.open_in_editor(&file),
            (FileAction::ShowInFiles, _, Some(file)) => self.show_in_files(&file),
            (FileAction::CopyPaths, _, Some(_)) => {
                let mut paths: Vec<&str> = selected.iter().map(|(change, _)| change.path.as_str()).collect();
                paths.dedup();
                self.copy(&paths.join("\n"));
            }
            _ => {}
        }
    }

    pub fn toggle_files(&self, repo: &Rc<RepoModel>, items: Vec<Item>) {
        let repo = repo.clone();
        spawn(async move { repo.toggle(items).await });
    }

    pub fn copy(&self, text: &str) {
        self.view.copy(self, text);
    }

    /// The size of the code, in steps or back to the usual one.
    fn change_code_size(self: &Rc<Self>, step: Option<f32>) {
        self.update_settings(|settings| {
            let size = step.map_or(CODE_FONT_SIZE, |step| settings.code_font_size + step);
            settings.code_font_size = size.clamp(9.0, 24.0);
        });
    }

    fn file_dialog(&self, title: SharedString) -> rfd::AsyncFileDialog {
        let dialog = rfd::AsyncFileDialog::new().set_title(title.as_str());
        match self.window.upgrade() {
            Some(window) => dialog.set_parent(&window.window().window_handle()),
            None => dialog,
        }
    }

    /// Asks for the program of an app. `None` if the user does not choose any.
    pub async fn choose_app(&self) -> Option<String> {
        let dialog = self.file_dialog(self.text(|strings| strings.invoke_app_prompt()));
        let dialog = if cfg!(target_os = "macos") {
            dialog.set_directory("/Applications").add_filter("App", &["app"])
        } else if cfg!(windows) {
            let programs = std::env::var_os("ProgramFiles").unwrap_or_default();
            dialog.set_directory(programs).add_filter("App", &["exe", "cmd", "bat"])
        } else {
            dialog.set_directory("/usr/bin")
        };
        Some(dialog.pick_file().await?.path().to_string_lossy().into_owned())
    }

    /// Asks for a folder to look for repositories in.
    async fn add_folder(self: &Rc<Self>) {
        let dialog = self.file_dialog(self.text(|strings| strings.invoke_folder_prompt()));
        let Some(folder) = dialog.pick_folder().await else { return };
        let path = folder.path().to_string_lossy().into_owned();
        if !self.settings.borrow().root_folders.contains(&path) {
            self.update_settings(|settings| settings.root_folders.push(path));
        }
    }

    // MARK: Agents

    /// Reads what the agents say, now and each time that they say something.
    fn follow_agents(self: &Rc<Self>) {
        let store = self.agents.clone();
        let app = self.clone();
        spawn(async move {
            let watcher = blocking(move || {
                store.create().ok()?;
                FolderWatcher::start(store.folder(), || {
                    slint::invoke_from_event_loop(|| {
                        let app = APP.with(|slot| slot.borrow().clone());
                        if let Some(app) = app {
                            app.read_agents();
                        }
                    })
                    .ok();
                })
            });
            *app.agents_watcher.borrow_mut() = watcher.await;
            app.read_agents();
        });
    }

    fn read_agents(self: &Rc<Self>) {
        // Several files change at once.
        if self.reads_agents.replace(true) {
            return;
        }
        let app = self.clone();
        spawn(async move {
            sleep(Duration::from_millis(100)).await;
            app.reads_agents.set(false);
            let store = app.agents.clone();
            let sessions = blocking(move || store.sessions()).await;
            app.seen_sessions
                .borrow_mut()
                .retain(|id, at| sessions.iter().any(|session| session.id() == *id && session.at <= *at));
            *app.sessions.borrow_mut() = sessions;
            if let Some(repo) = app.selected_repo() {
                repo.load_comments().await;
            }
            app.changed();
        });
    }

    /// The sessions that work in the folder of a repository, or in one inside of it.
    pub fn sessions_in(&self, repo: &RepoModel) -> Vec<Session> {
        let repos = self.repos.borrow();
        let is_nearest = |session: &&Session| {
            session.cwd.starts_with(&repo.real_path)
                && !repos.iter().any(|other| {
                    other.real_path != repo.real_path
                        && other.real_path.starts_with(&repo.real_path)
                        && session.cwd.starts_with(&other.real_path)
                })
        };
        self.sessions.borrow().iter().filter(is_nearest).cloned().collect()
    }

    /// What matters most to the user of the agents in a repository. A turn that ended and was attended to does not.
    pub fn agent_in(&self, repo: &RepoModel) -> Option<Session> {
        let seen = self.seen_sessions.borrow();
        let is_new = |session: &Session| {
            session.state != State::Finished || seen.get(&session.id()).is_none_or(|at| *at < session.at)
        };
        // The newest of the most urgent ones: they come in that order.
        let sessions = self.sessions_in(repo).into_iter().filter(is_new);
        sessions.reduce(|one, other| if other.state > one.state { other } else { one })
    }

    /// The user looked at the repository and goes on to something else.
    fn attended(&self, repo: &RepoModel) {
        let finished = self.sessions_in(repo).into_iter().filter(|session| session.state == State::Finished);
        self.seen_sessions.borrow_mut().extend(finished.map(|session| (session.id(), session.at)));
    }

    pub async fn load_connections(&self) {
        let environment = self.runner().environment().clone();
        let read = move || Agent::ALL.map(|agent| (agent, connect::connection(agent, &environment)));
        *self.connections.borrow_mut() = blocking(read).await.into_iter().collect();
        self.changed();
    }

    /// Shows what would change in the configuration of an agent, and does it if the user agrees.
    pub async fn connect_agent(self: Rc<Self>, agent: Agent, connects: bool) {
        let environment = self.runner().environment().clone();
        let known = environment.clone();
        let plan = blocking(move || connect::plan(agent, connects, &known)).await;
        let result = match plan {
            Err(problem) => Err(problem),
            Ok(plan) => {
                let file = settings::shown_path(&plan.file.to_string_lossy());
                let copy = settings::shown_path(&plan.copy().to_string_lossy());
                let name: SharedString = agent.name().into();
                let question = Question {
                    title: self.text(|strings| strings.invoke_connect_question(name.clone(), connects)),
                    message: self.text(|strings| {
                        strings.invoke_connect_message(name.clone(), file.into(), copy.into(), connects)
                    }),
                    details: plan.added.as_str().into(),
                    confirm: self.text(|strings| strings.invoke_connect(connects)),
                    ..Default::default()
                };
                if !self.confirm(question).await {
                    return;
                }
                blocking(move || plan.apply(&environment)).await
            }
        };
        self.load_connections().await;
        match result {
            Ok(has_server) => {
                let is_codex = agent == Agent::Codex;
                let message = self.text(|strings| strings.invoke_connected(agent.name().into(), connects, is_codex));
                if has_server {
                    self.toast(ToastStyle::Success, message, None, None);
                } else {
                    let command = connect::server_command(agent, connects);
                    let details = self.text(|strings| strings.invoke_server_problem(command.into(), connects));
                    self.toast(ToastStyle::Warning, message, Some(details.into()), None);
                }
            }
            Err(problem) => {
                let message = self.text(|strings| strings.invoke_connection_problem(problem));
                self.toast(ToastStyle::Error, message, None, None);
            }
        }
    }

    // MARK: Quitting

    fn busy_repos(&self) -> Vec<String> {
        let writes = |repo: &&Rc<RepoModel>| !matches!(repo.activity.get(), Activity::None | Activity::Fetching);
        self.repos.borrow().iter().filter(writes).map(|repo| repo.name.clone()).collect()
    }

    pub fn is_busy(&self) -> bool {
        !self.busy_repos().is_empty()
    }

    /// Ends the app, asking first if git is writing somewhere.
    pub fn quit(self: &Rc<Self>) {
        let busy = self.busy_repos();
        if busy.is_empty() {
            self.save_now();
            slint::quit_event_loop().ok();
            return;
        }
        let question = Question {
            title: self.text(|strings| strings.invoke_still_working()),
            message: self.text(|strings| strings.invoke_still_working_message(busy.join(", ").into())),
            confirm: self.text(|strings| strings.invoke_quit_when_finished()),
            alternative: self.text(|strings| strings.invoke_quit_now()),
            ..Default::default()
        };
        let app = self.clone();
        spawn(async move {
            let choice = app.ask(question).await;
            while choice == 1 && !app.busy_repos().is_empty() {
                sleep(Duration::from_millis(200)).await;
            }
            if choice != 0 {
                app.save_now();
                slint::quit_event_loop().ok();
            }
        });
    }
}
