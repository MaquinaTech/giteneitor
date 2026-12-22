//! Everything a branch changes, committed or not, and what the user has already reviewed of it.

use std::collections::HashMap;

use crate::snapshot::{Index, Version, Versions};
use crate::{ChangeKind, FileChange, FileDiff, GitError, Repository, RunOptions};

type Result<T> = std::result::Result<T, GitError>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reviewed {
    #[default]
    No,
    Yes,
    /// It was reviewed, and it has changed since.
    Changed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewFile {
    /// What happened to the file, in `unstaged`.
    pub change: FileChange,
    pub reviewed: Reviewed,
    /// The name that git gives to its content, if it is known without reading the file: nobody touched it since it was
    /// staged. Empty if it was deleted.
    pub content: Option<String>,
    /// The same of the versions in the commits of the branch.
    pub past: Vec<String>,
}

impl ReviewFile {
    /// The version of this worktree is one that `other`, of another worktree, has or had: only one of them changed it.
    pub fn is_inherited(&self, other: &Self) -> bool {
        self.content
            .as_ref()
            .is_some_and(|content| other.content.as_ref() == Some(content) || other.past.contains(content))
    }
}

/// The files that are different from the commit where the branch started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Review {
    /// That commit.
    pub base: String,
    /// Since then.
    pub commits: usize,
    pub files: Vec<ReviewFile>,
}

impl Repository {
    /// What this branch changes against `base` (`origin/main`). `None` if they have nothing in common.
    pub fn review(&self, base: &str) -> Result<Option<Review>> {
        let output = self.try_read(&["merge-base", "--end-of-options", base, "HEAD"])?;
        let base = output.trimmed();
        if !output.success() || base.is_empty() {
            return Ok(None);
        }
        let commits = self.read(&["rev-list", "--count", &format!("{base}..HEAD")])?.trimmed().parse().unwrap_or(0);
        let changes = self.changes_since(&base)?;
        let mut past = if commits > 0 { self.past_versions(&base)? } else { HashMap::new() };
        let marks = self.stored_versions(&self.review_reference()?)?;
        let marked: Vec<&str> =
            changes.iter().map(|(change, _)| change.path.as_str()).filter(|path| marks.contains_key(*path)).collect();
        let now = self.versions_to_review(&marked, false)?;
        let files = changes.into_iter().map(|(change, content)| {
            let reviewed = match marks.get(&change.path) {
                None => Reviewed::No,
                Some(version) if now.get(&change.path) == Some(version) => Reviewed::Yes,
                Some(_) => Reviewed::Changed,
            };
            let past = past.remove(&change.path).unwrap_or_default();
            ReviewFile { change, reviewed, content, past }
        });
        Ok(Some(Review { commits, files: files.collect(), base }))
    }

    /// Those on the disk. The version of a submodule is its commit.
    fn versions_to_review(&self, paths: &[&str], store: bool) -> Result<Versions> {
        let mut versions = self.versions_on_disk(paths, store)?;
        for path in paths {
            if path.ends_with('/') || versions.contains_key(*path) {
                continue;
            }
            // It runs nothing of the submodule.
            let options = RunOptions { offline: true, allow_failure: true, ..Default::default() };
            let arguments = ["rev-parse", "--verify", "--quiet", "HEAD"];
            let commit = self.runner().run(&arguments, &self.path().join(path), options)?;
            if commit.success() {
                let version = Version { mode: "160000".to_owned(), hash: commit.trimmed() };
                versions.insert((*path).to_owned(), Some(version));
            }
        }
        Ok(versions)
    }

    /// The versions of each file in the newest commits since `base`.
    fn past_versions(&self, base: &str) -> Result<HashMap<String, Vec<String>>> {
        let range = format!("{base}..HEAD");
        // To show signatures git runs the program that the repository says.
        let arguments = [
            "log",
            "--no-show-signature",
            "--no-ext-diff",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-renames",
            "--format=",
            "-n500",
            &range,
            "--",
        ];
        let mut past: HashMap<String, Vec<String>> = HashMap::new();
        for (change, content) in parse_all(&self.read(&arguments)?.text()) {
            past.entry(change.path).or_default().extend(content);
        }
        Ok(past)
    }

    /// The files on the disk that are different from those of commit `base`, by path.
    fn changes_since(&self, base: &str) -> Result<Vec<Changed>> {
        let arguments = [
            "diff",
            "--no-ext-diff",
            "--raw",
            "-z",
            "--no-abbrev",
            "--find-renames",
            "--ignore-submodules=dirty",
            base,
            "--",
        ];
        let output = self.read(&arguments)?.text();
        let mut changes = parse_raw(&output);
        let new = self.read(&["ls-files", "--others", "--exclude-standard", "-z"])?.text();
        for path in new.split('\0').filter(|path| !path.is_empty() && !path.ends_with('/')) {
            // It is in the commit and on the disk, but not in the index.
            changes.retain(|(change, _)| change.path != path);
            changes.push((FileChange::new(path, None, Some(ChangeKind::Untracked)), None));
        }
        changes.sort_by(|(one, _), (other, _)| one.path.cmp(&other.path));
        Ok(changes)
    }

    /// Diff of one file of a review, against commit `base` or, with `since_review`, against the version that the user
    /// reviewed. Also the version of the file that it shows, for `mark_reviewed`.
    pub fn review_diff(
        &self, base: &str, change: &FileChange, since_review: bool, max_bytes: usize,
    ) -> Result<(Option<FileDiff>, Option<Version>)> {
        // Before the diff: if the file changes in between, what was seen is not what will be found.
        let path = change.path.as_str();
        let seen = self.versions_to_review(&[path], false)?.remove(path).flatten();
        let mark = if since_review { self.stored_versions(&self.review_reference()?)?.remove(path) } else { None };
        let diff = match mark {
            Some(Some(version)) => {
                let index = Index::new();
                self.fill_index(&index, [(path.to_owned(), &version)].into_iter())?;
                let change = FileChange::new(path, None, Some(ChangeKind::Modified));
                self.file_diff(&["-U3"], &change, Some(index.path()), max_bytes)?
            }
            Some(None) => self.new_file_diff(path, max_bytes),
            None if change.is_untracked() => self.diff(change, false, 3, max_bytes)?,
            None => self.file_diff(&["-U3", base], change, None, max_bytes)?,
        };
        Ok((diff, seen))
    }

    /// Marks files as reviewed as they are now. `seen`: the version of one of them that the user was looking at. If it
    /// is not the one on the disk any more, nothing is marked and the result is `false`.
    pub fn mark_reviewed(&self, paths: &[&str], seen: Option<(&str, &Option<Version>)>) -> Result<bool> {
        let versions = self.versions_to_review(paths, true)?;
        if seen.is_some_and(|(path, version)| versions.get(path).is_some_and(|now| now != version)) {
            return Ok(false);
        }
        let reference = self.review_reference()?;
        let mut marks = self.stored_versions(&reference)?;
        for path in versions.keys() {
            // A folder that is now a file, or the opposite.
            let is_inside =
                |inner: &str, outer: &str| inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with('/'));
            marks.retain(|other, _| !is_inside(other, path) && !is_inside(path, other));
        }
        marks.extend(versions);
        self.store_marks(&reference, &marks)?;
        Ok(true)
    }

    pub fn unmark_reviewed(&self, paths: &[&str]) -> Result<()> {
        let reference = self.review_reference()?;
        let mut marks = self.stored_versions(&reference)?;
        marks.retain(|path, _| !paths.contains(&path.as_str()));
        self.store_marks(&reference, &marks)
    }

    fn store_marks(&self, reference: &str, marks: &Versions) -> Result<()> {
        if marks.is_empty() {
            self.update_references(&["-d", reference], None)?;
        } else {
            self.update_references(&[reference, &self.store_versions(marks)?], None)?;
        }
        self.delete_old_marks()
    }

    /// The marks of branches that do not exist any more.
    fn delete_old_marks(&self) -> Result<()> {
        let format = "--format=%(refname)";
        let output = self.read(&["for-each-ref", format, "refs/heads", REVIEWS])?.text();
        let (marks, branches): (Vec<&str>, Vec<&str>) = output.lines().partition(|name| name.starts_with(REVIEWS));
        let exists = |mark: &str| {
            branches
                .iter()
                .any(|branch| branch.strip_prefix("refs/heads/").is_some_and(|name| reference_of(name) == mark))
        };
        for mark in marks.into_iter().filter(|mark| !exists(mark)) {
            self.update_references(&["-d", mark], None)?;
        }
        Ok(())
    }

    /// Where the marks of the current branch are. Without a branch, only this worktree sees them.
    fn review_reference(&self) -> Result<String> {
        Ok(match self.current_branch_name()? {
            Some(branch) => reference_of(&branch),
            None => "refs/worktree/giteneitor/review".to_owned(),
        })
    }
}

const REVIEWS: &str = "refs/giteneitor/review/";

/// In a single level, because a branch can have the name of a folder of another one that was deleted.
fn reference_of(branch: &str) -> String {
    format!("{REVIEWS}{}", branch.replace('%', "%25").replace('/', "%2F"))
}

/// A change, and what `ReviewFile::content` says.
type Changed = (FileChange, Option<String>);

/// Parses `git diff --raw -z`.
pub(crate) fn parse_raw(output: &str) -> Vec<Changed> {
    let mut changes: Vec<Changed> = Vec::new();
    for (change, content) in parse_all(output) {
        // A file with conflicts comes twice.
        match changes.iter_mut().find(|(other, _)| other.path == change.path) {
            Some(other) if change.unstaged == Some(ChangeKind::Conflicted) => *other = (change, None),
            Some(_) => {}
            None => changes.push((change, content)),
        }
    }
    changes
}

/// `:mode mode hash hash status`, and one path, or two if it was renamed, for each one.
fn parse_all(output: &str) -> Vec<Changed> {
    let mut changes = Vec::new();
    let mut fields = output.split('\0');
    while let Some(record) = fields.next() {
        let Some(record) = record.trim_start().strip_prefix(':').map(|record| record.split(' ')) else { continue };
        let [_, _, _, hash, code] = record.collect::<Vec<_>>()[..] else { continue };
        let Some(first) = fields.next() else { break };
        let kind = match code.as_bytes().first() {
            Some(b'A') => ChangeKind::Added,
            Some(b'D') => ChangeKind::Deleted,
            Some(b'R') => ChangeKind::Renamed,
            Some(b'C') => ChangeKind::Copied,
            Some(b'T') => ChangeKind::TypeChanged,
            Some(b'U') => ChangeKind::Conflicted,
            _ => ChangeKind::Modified,
        };
        let is_moved = matches!(kind, ChangeKind::Renamed | ChangeKind::Copied);
        let Some(path) = (if is_moved { fields.next() } else { Some(first) }) else { break };
        let change =
            FileChange { original_path: is_moved.then(|| first.to_owned()), ..FileChange::new(path, None, Some(kind)) };
        let content = match kind {
            ChangeKind::Deleted => Some(String::new()),
            // Only zeros: it is different from the one in the index.
            _ => Some(hash.to_owned()).filter(|hash| hash.contains(|digit| digit != '0')),
        };
        changes.push((change, content));
    }
    changes
}
