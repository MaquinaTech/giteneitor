//! Worktrees: a folder and a branch for each agent, so that they do not step on each other.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use giteneitor_core::{Branch, ReviewFile, linked_worktrees};

use crate::agents::State;
use crate::app::{App, Question};
use crate::document::visible;
use crate::repo::RepoModel;
use crate::settings::shown_path;
use crate::tasks::blocking;
use crate::ui::{Activity, ToastStyle};

/// The branch of a new worktree.
pub enum NewBranch {
    Existing(Branch),
    /// Its name and what it starts from. `None`: the current commit.
    New(String, Option<String>),
}

/// The name of a worktree in the list. Some agents give every folder the name of the repository, inside another one
/// that is different.
pub fn worktree_name(path: &Path, main: Option<&Path>) -> Option<String> {
    let name = path.file_name()?;
    let is_repeated = main.is_some_and(|main| main.file_name() == Some(name));
    let name = if is_repeated { path.parent()?.file_name()? } else { name };
    Some(name.to_string_lossy().into_owned())
}

/// A free folder next to the repository, for a branch.
pub fn folder_for(main: &Path, branch: &str) -> PathBuf {
    let folder = main.with_file_name(format!("{}.worktrees", main.file_name().unwrap_or_default().to_string_lossy()));
    // Characters that Windows does not allow in names.
    let name: String =
        branch.chars().map(|character| if r#"/\:*?"<>|"#.contains(character) { '-' } else { character }).collect();
    let first = folder.join(&name);
    let mut others = (2..).map(|number| folder.join(format!("{name}-{number}")));
    if first.exists() { others.find(|folder| !folder.exists()).unwrap_or(first) } else { first }
}

impl App {
    /// The other working folders of the same repository.
    pub fn relatives(&self, repo: &RepoModel) -> Vec<Rc<RepoModel>> {
        let family = repo.family();
        self.repos
            .borrow()
            .iter()
            .filter(|other| other.path != repo.path && other.family() == family)
            .cloned()
            .collect()
    }

    /// The files that other worktrees of the same repository have changed too, and the names of those worktrees.
    pub fn shared_files(&self, repo: &RepoModel) -> BTreeMap<String, Vec<String>> {
        let mut shared: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let Some(mine) = repo.review.borrow().clone() else { return shared };
        for other in self.relatives(repo) {
            let Some(theirs) = other.review.borrow().clone() else { continue };
            let theirs: HashMap<&str, &ReviewFile> =
                theirs.files.iter().map(|file| (file.change.path.as_str(), file)).collect();
            for file in &mine.files {
                let is_shared = |their: &&ReviewFile| !their.is_inherited(file) && !file.is_inherited(their);
                if theirs.get(file.change.path.as_str()).is_some_and(is_shared) {
                    shared.entry(file.change.path.clone()).or_default().push(visible(&other.name));
                }
            }
        }
        shared
    }

    /// Another worktree in the same place would get the comments of one that was deleted, here or in a terminal.
    /// `repos`: those that are left. If the repository is not there either, its disk may not be connected.
    pub fn forget_comments(&self, repos: &[Rc<RepoModel>]) {
        for old in self.repos.borrow().iter().filter(|old| !repos.iter().any(|repo| repo.path == old.path)) {
            if old.main.borrow().as_ref().is_some_and(|main| main.exists()) && !old.path.exists() {
                self.agents.save_comments(&old.path, Vec::new()).ok();
            }
        }
    }

    /// Creates a worktree next to the repository and opens it.
    pub async fn create_worktree(self: Rc<Self>, repo: Rc<RepoModel>, branch: NewBranch) {
        let name = match &branch {
            NewBranch::Existing(branch) => branch.local_name().to_owned(),
            NewBranch::New(name, _) => name.clone(),
        };
        let main = repo.family().to_owned();
        let folder = {
            let name = name.clone();
            blocking(move || folder_for(&main, &name)).await
        };
        let path = folder.clone();
        let created = repo.perform(Activity::CreatingWorktree, move |repository| match branch {
            NewBranch::Existing(branch) => repository.add_worktree_for(&path, &branch),
            NewBranch::New(name, start) => repository.add_worktree(&path, &name, start.as_deref()),
        });
        if created.await.is_none() {
            return;
        }
        self.scan().await;
        self.select(Some(folder.clone()));
        let message =
            self.text(|strings| strings.invoke_worktree_created(shown_path(&folder.to_string_lossy()).into()));
        self.toast(ToastStyle::Success, message, None, None);
    }

    /// Deletes a worktree after asking. What is not committed is saved before.
    pub async fn remove_worktree(self: Rc<Self>, repo: Rc<RepoModel>) {
        let main = repo.main.borrow().clone().and_then(|main| self.repo(&main));
        let Some(main) = main else { return };
        if repo.is_busy() || main.is_busy() {
            return;
        }
        let works = self.sessions_in(&repo).iter().any(|session| session.state != State::Finished);
        if works {
            self.toast(ToastStyle::Warning, self.text(|strings| strings.invoke_agent_is_there()), None, None);
            return;
        }
        // What the user decides about.
        repo.refresh_now().await;
        let seen = repo.status();
        let branch = seen.head.branch.clone();
        let (repository, changes) = (repo.repository(), seen.changes.clone());
        let big = blocking(move || repository.too_big_to_save(&changes)).await;
        let question = Question {
            title: self.text(|strings| strings.invoke_remove_worktree_question(visible(&repo.name).into())),
            message: self.text(|strings| {
                strings.invoke_remove_worktree_message(
                    shown_path(&repo.path.to_string_lossy()).into(),
                    seen.changes.len() as i32,
                    visible(branch.as_deref().unwrap_or_default()).into(),
                )
            }),
            details: self.not_saved(&big),
            confirm: self.text(|strings| strings.invoke_remove_worktree()),
            alternative: if branch.is_some() {
                self.text(|strings| strings.invoke_remove_worktree_and_branch())
            } else {
                Default::default()
            },
            destructive: true,
        };
        let choice = self.ask(question).await;
        if choice == 0 {
            return;
        }
        let (worktree, path, seen) = (repo.repository(), main.path.clone(), (*seen).clone());
        let work = move |repository: &giteneitor_core::Repository| {
            let result = repository.remove_worktree(&worktree, &seen, choice == 2);
            // Whether the folder is still there, even if the branch could not be deleted.
            let is_gone = !linked_worktrees(repository.path()).iter().any(|other| other == worktree.path());
            Ok((result, is_gone && !worktree.path().exists()))
        };
        let Some((result, is_gone)) = main.perform(Activity::RemovingWorktree, work).await else { return };
        if is_gone {
            if self.is_selected(&repo.path) {
                self.select(Some(path));
            }
            self.scan().await;
        }
        match result {
            Ok(_) => {
                self.toast(ToastStyle::Success, self.text(|strings| strings.invoke_worktree_removed()), None, None);
            }
            Err(error) => main.report(&error),
        }
    }
}
