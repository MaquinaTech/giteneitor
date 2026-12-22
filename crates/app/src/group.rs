//! Every repository of a folder at once: their state, and what is done in all of them.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use giteneitor_core::{CancelToken, GitError, Repository, SwitchResult, fuzzy_filter};
use slint::SharedString;

use crate::app::{App, PARALLEL, Question};
use crate::repo::RepoModel;
use crate::tasks::{for_each, spawn};
use crate::ui::{Activity, GroupAction, ResultState, ToastStyle};

/// Branch names suggested to switch to.
const SUGGESTIONS: usize = 6;

#[derive(Default)]
pub struct Group {
    pub name: String,
    /// The branch to switch to, as it is typed.
    pub target: RefCell<String>,
    /// The repositories to switch. None: all of them.
    pub picked: RefCell<HashSet<PathBuf>>,
    /// How the last action went in each repository.
    pub results: RefCell<HashMap<PathBuf, (ResultState, SharedString)>>,
    pub running: Cell<bool>,
    /// Stop what the last action is doing in each repository, and only that.
    cancels: RefCell<HashMap<PathBuf, CancelToken>>,
}

/// The branch that most repositories are on, if several share one.
pub fn common_branch(repos: &[Rc<RepoModel>]) -> Option<String> {
    let branches: Vec<String> = repos.iter().filter_map(|repo| repo.head().branch).collect();
    let common = by_count(branches.iter().cloned()).into_iter().next()?;
    (branches.iter().filter(|branch| **branch == common).count() > 1).then_some(common)
}

/// The names without repetitions, the most common ones first.
fn by_count(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for name in names {
        *counts.entry(name).or_default() += 1;
    }
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_by(|(name, count), (other, times)| times.cmp(count).then_with(|| name.cmp(other)));
    counts.into_iter().map(|(name, _)| name).collect()
}

impl Group {
    /// Names of branches that match what is typed, the most common ones first.
    pub fn suggestions(&self, repos: &[Rc<RepoModel>]) -> Vec<String> {
        let names = repos.iter().flat_map(|repo| {
            let branches = repo.branches.borrow();
            let names: HashSet<&str> = branches.iter().map(|branch| branch.local_name()).collect();
            names.into_iter().filter(|name| *name != "HEAD").map(str::to_owned).collect::<Vec<_>>()
        });
        let target = self.target.borrow();
        let mut found = fuzzy_filter(by_count(names), target.trim(), |name| name);
        found.truncate(SUGGESTIONS);
        // Already typed.
        if found.first().is_some_and(|name| name == target.trim()) { Vec::new() } else { found }
    }

    pub fn toggle(&self, path: &Path) {
        let mut picked = self.picked.borrow_mut();
        if !picked.remove(path) {
            picked.insert(path.to_owned());
        }
    }

    fn count(&self, state: ResultState) -> i32 {
        self.results.borrow().values().filter(|(other, _)| *other == state).count() as i32
    }
}

impl App {
    pub fn repos_in(&self, group: &str) -> Vec<Rc<RepoModel>> {
        // Not the worktrees: each one has its own branch, which is the reason for having them.
        let is_in = |repo: &&Rc<RepoModel>| repo.group.borrow().as_deref() == Some(group) && !repo.is_worktree();
        self.repos.borrow().iter().filter(is_in).cloned().collect()
    }

    /// Shows a group instead of a repository.
    pub fn select_group(self: &Rc<Self>, name: &str) {
        if self.group.borrow().as_ref().is_some_and(|group| group.name == name) {
            return;
        }
        self.deselect();
        let running = self.running_group.borrow().clone().filter(|group| group.name == name && group.running.get());
        let group = running.unwrap_or_else(|| Rc::new(Group { name: name.to_owned(), ..Default::default() }));
        *self.group.borrow_mut() = Some(group);
        self.changed();
        // For their names.
        let repos = self.repos_in(name);
        spawn(async move { for_each(repos, PARALLEL, |repo| async move { repo.load_branches().await }).await });
    }

    /// Fetches, pulls or switches the branch in the group's repositories.
    pub fn run_in_group(self: &Rc<Self>, action: GroupAction) {
        let Some(group) = self.group.borrow().clone() else { return };
        if action == GroupAction::Stop {
            group.cancels.borrow().values().for_each(CancelToken::cancel);
            return;
        }
        let mut repos = self.repos_in(&group.name);
        let target = group.target.borrow().trim().to_owned();
        if action == GroupAction::Switch {
            let picked = group.picked.borrow();
            repos.retain(|repo| picked.is_empty() || picked.contains(&repo.path));
            if target.is_empty() {
                return;
            }
        }
        let app = self.clone();
        spawn(async move {
            if action == GroupAction::Switch {
                let question = Question {
                    title: app.text(|strings| strings.invoke_switch_group(repos.len() as i32, target.as_str().into())),
                    message: app.text(|strings| strings.invoke_switch_group_message()),
                    confirm: app.text(|strings| strings.invoke_switch_branch()),
                    ..Default::default()
                };
                if !app.confirm(question).await {
                    return;
                }
            }
            app.run_in_all(group, repos, action, target).await;
        });
    }

    async fn run_in_all(
        self: &Rc<Self>, group: Rc<Group>, repos: Vec<Rc<RepoModel>>, action: GroupAction, target: String,
    ) {
        if repos.is_empty() || group.running.replace(true) {
            return;
        }
        *group.cancels.borrow_mut() = repos.iter().map(|repo| (repo.path.clone(), CancelToken::new())).collect();
        *self.running_group.borrow_mut() = Some(group.clone());
        let waiting = |repo: &Rc<RepoModel>| (repo.path.clone(), (ResultState::Running, SharedString::new()));
        *group.results.borrow_mut() = repos.iter().map(waiting).collect();
        self.changed();
        let (app, each) = (self.clone(), group.clone());
        for_each(repos, PARALLEL, move |repo| {
            let (app, group, target) = (app.clone(), each.clone(), target.clone());
            async move {
                let cancel = group.cancels.borrow().get(&repo.path).cloned().unwrap_or_default();
                let result = if cancel.is_cancelled() {
                    (ResultState::Skipped, app.text(|strings| strings.invoke_stopped()))
                } else {
                    app.act_in_group(&repo, action, target, cancel).await
                };
                group.results.borrow_mut().insert(repo.path.clone(), result);
                app.changed();
                // Only while they are needed: see `deselect`.
                if app.group.borrow().as_ref().is_some_and(|open| Rc::ptr_eq(open, &group)) {
                    repo.load_branches().await;
                }
            }
        })
        .await;
        group.running.set(false);
        self.running_group.take();
        let (done, failed) = (group.count(ResultState::Done), group.count(ResultState::Failed));
        let message =
            self.text(|strings| strings.invoke_group_result(action, done, group.count(ResultState::Skipped), failed));
        let style = if failed == 0 { ToastStyle::Success } else { ToastStyle::Warning };
        self.toast(style, message, None, None);
    }

    async fn act_in_group(
        &self, repo: &Rc<RepoModel>, action: GroupAction, target: String, cancel: CancelToken,
    ) -> (ResultState, SharedString) {
        let result = match action {
            GroupAction::Fetch => repo
                .cancellable(cancel, Activity::Fetching, Repository::fetch)
                .await
                .map(|_| (ResultState::Done, self.text(|strings| strings.invoke_group_fetched()))),
            // The state may not be the one on screen: another action could be ahead in the queue.
            _ if repo.operation.get().is_some() => {
                Ok((ResultState::Skipped, self.text(|strings| strings.invoke_operation_in_progress())))
            }
            GroupAction::Pull if !repo.can_pull() => {
                Ok((ResultState::Skipped, self.text(|strings| strings.invoke_no_remote_branch())))
            }
            GroupAction::Pull => repo
                .cancellable(cancel, Activity::Pulling, Repository::pull)
                .await
                .map(|_| (ResultState::Done, self.text(|strings| strings.invoke_group_pulled()))),
            GroupAction::Switch | GroupAction::Stop => {
                let name = target.clone();
                let switch = move |repository: &Repository| repository.switch_to_branch(&name);
                repo.cancellable(cancel, Activity::Switching, switch).await.map(|result| match result {
                    SwitchResult::Switched => {
                        (ResultState::Done, self.text(|strings| strings.invoke_switched(target.as_str().into())))
                    }
                    SwitchResult::AlreadyOnBranch => {
                        (ResultState::Done, self.text(|strings| strings.invoke_already_on_branch()))
                    }
                    SwitchResult::NotFound => {
                        (ResultState::Skipped, self.text(|strings| strings.invoke_no_such_branch()))
                    }
                })
            }
        };
        result.unwrap_or_else(|error: GitError| {
            if error.is_cancelled() {
                (ResultState::Skipped, self.text(|strings| strings.invoke_stopped()))
            } else {
                (ResultState::Failed, error.to_string().into())
            }
        })
    }
}
