//! Linked worktrees: other working folders of the same repository, where agents usually work.

use std::fs;
use std::path::{Path, PathBuf};

use crate::i18n::localized;
use crate::{Branch, ErrorKind, GitError, RepoStatus, Repository, RestorePoint, RestoreReason, UntrackedFiles, paths};

type Result<T> = std::result::Result<T, GitError>;

/// The linked worktrees of the repository in `folder`, wherever they are, without running git. Empty for a worktree.
pub fn linked_worktrees(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder.join(".git").join("worktrees")) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            let entry = entry.path();
            // The path of its `.git` file.
            let link = paths::read_small(&entry.join("gitdir"))?;
            let link = paths::resolve(link.trim(), &entry);
            let worktree = link.parent()?;
            // A repository can name any folder: it is only its worktree if the folder says the same.
            let back = paths::read_small(&link)?;
            let back = paths::resolve(back.lines().next()?.strip_prefix("gitdir:")?.trim(), worktree);
            (paths::real_path(&back) == paths::real_path(&entry)).then(|| worktree.to_owned())
        })
        .collect();
    found.sort();
    found
}

/// Why the worktree in `folder` is locked, as its agent wrote it, or an empty text. `None` if it is not.
pub fn worktree_lock(folder: &Path) -> Option<String> {
    let link = paths::read_small(&folder.join(".git"))?;
    let git_directory = paths::resolve(link.lines().next()?.strip_prefix("gitdir:")?.trim(), folder);
    let lock = git_directory.join("locked");
    lock.exists().then(|| paths::read_small(&lock).unwrap_or_default().trim().to_owned())
}

/// What `git ls-files -v --stage` says of a file.
struct Entry<'a> {
    path: &'a str,
    hash: &'a str,
    is_submodule: bool,
    /// The status does not tell if it changes.
    is_hidden: bool,
}

impl<'a> Entry<'a> {
    /// `tag mode hash stage\tpath`
    fn parse(record: &'a str) -> Option<Self> {
        let (fields, path) = record.split_once('\t')?;
        let [tag, mode, hash, _] = fields.split(' ').collect::<Vec<_>>()[..] else { return None };
        let is_hidden = tag == "S" || tag.chars().all(|letter| letter.is_ascii_lowercase());
        Some(Self { path, hash, is_submodule: mode == "160000", is_hidden })
    }
}

impl Repository {
    /// Creates a worktree in `folder` with a new branch `name`, from `start` or from the current commit.
    pub fn add_worktree(&self, folder: &Path, name: &str, start: Option<&str>) -> Result<()> {
        let folder = folder.to_string_lossy();
        self.git(&["worktree", "add", "--no-track", "-b", name, "--", &folder, start.unwrap_or("HEAD")])?;
        Ok(())
    }

    /// Creates a worktree in `folder` with a branch that exists. A remote one gets its local branch.
    pub fn add_worktree_for(&self, folder: &Path, branch: &Branch) -> Result<()> {
        let (folder, local) = (folder.to_string_lossy(), branch.local_name());
        if branch.is_remote() && !self.reference_exists(&format!("refs/heads/{local}"))? {
            self.git(&["worktree", "add", "--track", "-b", local, "--", &folder, &branch.name])?;
        } else {
            self.git(&["worktree", "add", "--", &folder, local])?;
        }
        Ok(())
    }

    /// Deletes a linked worktree of this repository. What was not committed is saved first. Its branch stays, unless
    /// `delete_branch` is set and git knows that its commits are also somewhere else.
    ///
    /// Nothing is deleted if it is not as the user saw it (`seen`) or if an agent has it locked.
    pub fn remove_worktree(
        &self, worktree: &Repository, seen: &RepoStatus, delete_branch: bool,
    ) -> Result<Option<RestorePoint>> {
        let refuse = |message: String| Err(GitError::with_kind(&["worktree", "remove"], message, ErrorKind::Other));
        if let Some(reason) = worktree_lock(worktree.path()) {
            return refuse(localized("Not deleted: the worktree is locked. {}", &[&reason]));
        }
        let now = worktree.status(UntrackedFiles::All)?;
        if now.changes != seen.changes || now.head.commit != seen.head.commit || now.head.branch != seen.head.branch {
            return refuse(localized("Not deleted: the worktree has changed. Check it and try again.", &[]));
        }
        let nested: Vec<&str> =
            now.changes.iter().filter(|change| change.is_directory()).map(|change| change.path.as_str()).collect();
        if !nested.is_empty() {
            return refuse(localized("Not deleted because of its nested repositories: {}", &[&nested.join(", ")]));
        }
        let index = worktree.read(&["ls-files", "-v", "--stage", "-z"])?.text();
        let entries: Vec<Entry> = index.split('\0').filter_map(Entry::parse).collect();
        let submodules = |entry: &&Entry| entry.is_submodule && worktree.path().join(entry.path).join(".git").exists();
        if let Some(submodule) = entries.iter().find(submodules) {
            return refuse(localized("Not deleted because of its submodules: {}", &[submodule.path]));
        }
        let hidden: Vec<&str> = entries.iter().filter(|entry| entry.is_hidden).map(|entry| entry.path).collect();
        let versions = worktree.versions_on_disk(&hidden, false)?;
        let is_changed = |entry: &&Entry| {
            entry.is_hidden
                && versions.get(entry.path).and_then(Option::as_ref).is_some_and(|version| version.hash != entry.hash)
        };
        if let Some(entry) = entries.iter().find(is_changed) {
            let message =
                "Not deleted: {} has changes that git was told to ignore (skip-worktree or assume-unchanged).";
            return refuse(localized(message, &[entry.path]));
        }
        if now.head.branch.is_none() && now.head.commit.is_some() {
            let arguments = ["rev-list", "-n1", "HEAD", "--not", "--branches", "--remotes", "--tags"];
            if !worktree.read(&arguments)?.trimmed().is_empty() {
                let message = "Not deleted: it has commits that are in no branch. Create a branch there first.";
                return refuse(localized(message, &[]));
            }
        }
        let point = worktree.save_restore_point(RestoreReason::RemoveWorktree, &now.changes)?;
        let folder = worktree.path().to_string_lossy();
        self.git(&["worktree", "remove", "--force", "--", &folder])?;
        if let (true, Some(branch)) = (delete_branch, now.head.branch) {
            let deleted = self.git(&["branch", "-d", "--end-of-options", &branch]);
            if deleted.is_err() {
                let message = "The worktree was deleted, but the branch {} stays: it has commits that are not merged.";
                return refuse(localized(message, &[&branch]));
            }
        }
        Ok(point)
    }
}
