//! Versions of files kept in the repository apart from its branches: what the user reviewed, and what can be restored.
//!
//! They are trees with a reference of their own, so git never deletes them, and as they are not commits they do not
//! appear in its history (`git log --all`). The user's index is never touched: each operation has a temporary one.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::i18n::localized;
use crate::{ErrorKind, FileChange, GitError, GitOutput, Repository, RunOptions, UntrackedFiles};

type Result<T> = std::result::Result<T, GitError>;

/// Restore points kept in each repository. The oldest ones are deleted.
pub(crate) const MAX_RESTORE_POINTS: usize = 20;

/// Bigger files are not saved: they would stay in the repository's folder for a long time.
const MAX_SAVED_BYTES: u64 = 100_000_000;

const RESTORE_REFERENCES: &str = "refs/giteneitor/restore";

/// Nothing of the user's configuration changes how the temporary indexes work, nor refuses a file for its line ends.
/// Nor does the repository run any of its hooks.
const PLAIN_INDEX: &[&str] = &[
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.splitIndex=false",
    "-c",
    "core.untrackedCache=false",
    "-c",
    "index.sparse=false",
    "-c",
    "core.safecrlf=false",
];

/// The references of this app are not the business of the repository's hooks.
pub(crate) const NO_HOOKS: &[&str] = &["-c", "core.hooksPath=/dev/null"];

/// The content of a file as git stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub(crate) mode: String,
    pub(crate) hash: String,
}

/// By path. `None`: the file did not exist.
pub(crate) type Versions = BTreeMap<String, Option<Version>>;

/// A temporary index, outside of the repository so that nobody notices it.
pub(crate) struct Index(PathBuf);

impl Index {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("giteneitor-{}-{}.index", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let index = Self(std::env::temp_dir().join(name));
        // From a process with the same number that did not end well.
        index.delete();
        index
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    fn delete(&self) {
        fs::remove_file(&self.0).ok();
        fs::remove_file(self.0.with_extension("index.lock")).ok();
    }
}

impl Drop for Index {
    fn drop(&mut self) {
        self.delete();
    }
}

/// Why a restore point was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RestoreReason {
    /// The user asked for it.
    Manual,
    Discard,
    Abort,
    RemoveWorktree,
    /// Before restoring another one.
    Restore,
}

/// Files as they were at some moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestorePoint {
    reference: String,
    /// Seconds since 1970.
    pub created: i64,
    pub reason: RestoreReason,
    pub branch: Option<String>,
    pub files: usize,
    /// One of them.
    pub example: String,
}

/// What `RestorePoint` keeps besides the files.
#[derive(Serialize, Deserialize)]
struct Note {
    created: i64,
    reason: RestoreReason,
    branch: Option<String>,
    files: usize,
    example: String,
}

/// The result of restoring.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    pub files: usize,
    /// Not restored: there is a folder in their place.
    pub skipped: Vec<String>,
    /// What there was before, if it was different.
    pub before: Option<RestorePoint>,
}

impl Repository {
    /// Runs a command that only looks at the disk or adds contents, with a temporary index.
    pub(crate) fn git_on_index(&self, index: &Index, arguments: &[&str], input: Vec<u8>) -> Result<GitOutput> {
        let (input, index) = (Some(input), Some(index.path()));
        self.git_with(arguments, RunOptions { globals: PLAIN_INDEX, input, index, offline: true, ..Default::default() })
    }

    /// The versions of `paths` that are on the disk now. With `store` git keeps their contents; otherwise they are only
    /// good to compare. Folders (nested repositories, submodules) are left out. It fails if git cannot store a file.
    pub(crate) fn versions_on_disk(&self, paths: &[&str], store: bool) -> Result<Versions> {
        let mut versions = Versions::new();
        let mut present: Vec<&str> = Vec::new();
        for path in paths {
            let file = self.path().join(path);
            if path.ends_with('/') || file.join(".git").exists() {
                continue;
            }
            // Something else is in its place, or in the place of one of its folders: this file does not exist.
            versions.insert((*path).to_owned(), None);
            if !self.is_place_taken(path) && fs::symlink_metadata(&file).is_ok() {
                present.push(path);
            } else if store && path.contains('\u{fffd}') {
                // A name that is not valid text (only on Linux): the file may be there.
                return Err(not_saved(path));
            }
        }
        if present.is_empty() {
            return Ok(versions);
        }
        let index = Index::new();
        let mut arguments = vec!["update-index", "--add", "--remove"];
        if !store {
            arguments.push("--info-only");
        }
        arguments.extend(["-z", "--stdin"]);
        self.git_on_index(&index, &arguments, present.join("\0").into_bytes())?;
        let output = self.git_on_index(&index, &["ls-files", "--stage", "-z"], Vec::new())?;
        // `mode hash stage\tpath`
        for record in output.text().split('\0') {
            if let Some((fields, path)) = record.split_once('\t')
                && let [mode, hash, _] = fields.split(' ').collect::<Vec<_>>()[..]
            {
                let version = Version { mode: mode.to_owned(), hash: hash.to_owned() };
                versions.insert(path.to_owned(), Some(version));
            }
        }
        // git leaves out the names that it does not allow, without an error.
        match present.iter().find(|path| store && versions.get(**path) == Some(&None)) {
            // It may have been deleted meanwhile.
            Some(path) if fs::symlink_metadata(self.path().join(path)).is_ok() => Err(not_saved(path)),
            _ => Ok(versions),
        }
    }

    /// Runs a command that changes the references of this app.
    pub(crate) fn update_references(&self, arguments: &[&str], input: Option<Vec<u8>>) -> Result<GitOutput> {
        let options = RunOptions { globals: NO_HOOKS, input, ..Default::default() };
        self.git_with(&[&["update-ref"], arguments].concat(), options)
    }

    /// Puts `versions` in `index`, each path inside `folder`.
    pub(crate) fn fill_index<'a>(
        &self, index: &Index, versions: impl Iterator<Item = (String, &'a Version)>,
    ) -> Result<()> {
        let mut input = Vec::new();
        for (path, version) in versions {
            input.extend(format!("{} {} 0\t{path}\0", version.mode, version.hash).into_bytes());
        }
        self.git_on_index(index, &["update-index", "--add", "-z", "--index-info"], input)?;
        Ok(())
    }

    /// A tree with `versions`: in `files` those that exist, and in `deleted` an empty file for each of the others.
    pub(crate) fn store_versions(&self, versions: &Versions) -> Result<String> {
        let index = Index::new();
        let empty = self.git_on_index(&index, &["hash-object", "-w", "--stdin"], Vec::new())?.trimmed();
        let empty = Version { mode: "100644".to_owned(), hash: empty };
        let entries = versions.iter().map(|(path, version)| match version {
            Some(version) => (format!("files/{path}"), version),
            None => (format!("deleted/{path}"), &empty),
        });
        self.fill_index(&index, entries)?;
        Ok(self.git_on_index(&index, &["write-tree"], Vec::new())?.trimmed())
    }

    /// The versions in what `store_versions` made. Empty if `reference` does not exist.
    pub(crate) fn stored_versions(&self, reference: &str) -> Result<Versions> {
        let output = self.try_read(&["ls-tree", "-r", "-z", "--full-tree", "--end-of-options", reference])?;
        let mut versions = Versions::new();
        // `mode type hash\tpath`
        for record in output.text().split('\0').filter(|_| output.success()) {
            let Some((fields, path)) = record.split_once('\t') else { continue };
            let [mode, _, hash] = fields.split(' ').collect::<Vec<_>>()[..] else { continue };
            if let Some(path) = path.strip_prefix("files/") {
                let version = Version { mode: mode.to_owned(), hash: hash.to_owned() };
                versions.insert(path.to_owned(), Some(version));
            } else if let Some(path) = path.strip_prefix("deleted/") {
                versions.insert(path.to_owned(), None);
            }
        }
        Ok(versions)
    }

    // MARK: Restore points

    /// The files among `changes` that a restore point leaves out because they are very big.
    pub fn too_big_to_save(&self, changes: &[FileChange]) -> Vec<String> {
        let is_big = |change: &&FileChange| {
            let data = fs::symlink_metadata(self.path().join(&change.path));
            data.is_ok_and(|data| data.is_file() && data.len() > MAX_SAVED_BYTES)
        };
        changes.iter().filter(is_big).map(|change| change.path.clone()).collect()
    }

    /// Saves the files of `changes` as they are on the disk. `None` if there is nothing to save.
    pub fn save_restore_point(&self, reason: RestoreReason, changes: &[FileChange]) -> Result<Option<RestorePoint>> {
        let big: HashSet<String> = self.too_big_to_save(changes).into_iter().collect();
        let paths: Vec<&str> = changes
            .iter()
            .flat_map(|change| {
                let moved = change.unstaged == Some(crate::ChangeKind::Renamed);
                [Some(change.path.as_str()), change.original_path.as_deref().filter(|_| moved)]
            })
            .flatten()
            .filter(|path| !big.contains(*path))
            .collect();
        self.save_paths(reason, &paths)
    }

    /// Saves every change that is not committed.
    pub fn save_everything(&self, reason: RestoreReason) -> Result<Option<RestorePoint>> {
        self.save_restore_point(reason, &self.status(UntrackedFiles::All)?.changes)
    }

    fn save_paths(&self, reason: RestoreReason, paths: &[&str]) -> Result<Option<RestorePoint>> {
        let versions = self.versions_on_disk(paths, true)?;
        let Some((example, _)) = versions.first_key_value() else { return Ok(None) };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let note = Note {
            created: now.as_secs() as i64,
            reason,
            branch: self.current_branch_name()?,
            files: versions.len(),
            example: example.clone(),
        };
        let tree = self.store_versions(&versions)?;
        // A tag that has no name in `refs/tags`: the note and the files in one object.
        let text = serde_json::to_string(&note).unwrap_or_default();
        let tag = format!(
            "object {tree}\ntype tree\ntag giteneitor\ntagger Giteneitor <giteneitor@localhost> {} +0000\n\n{text}\n",
            note.created
        );
        let options = RunOptions { input: Some(tag.into_bytes()), offline: true, ..Default::default() };
        let object = self.git_with(&["mktag"], options)?.trimmed();
        // In order, also when two are made in the same moment.
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed) % 1000;
        let reference = format!("{RESTORE_REFERENCES}/{:013}-{number:03}", now.as_millis());
        self.update_references(&[&reference, &object], None)?;
        self.delete_old_restore_points()?;
        Ok(Some(note.into_point(reference)))
    }

    fn delete_old_restore_points(&self) -> Result<()> {
        let output = self.read(&["for-each-ref", "--sort=-refname", "--format=%(refname)", RESTORE_REFERENCES])?;
        let old: String =
            output.text().lines().skip(MAX_RESTORE_POINTS).map(|name| format!("delete {name}\n")).collect();
        if !old.is_empty() {
            self.update_references(&["--stdin"], Some(old.into_bytes()))?;
        }
        Ok(())
    }

    /// The newest first.
    pub fn restore_points(&self) -> Result<Vec<RestorePoint>> {
        let format = "--format=%(refname)%00%(contents)%00";
        let output = self.read(&["for-each-ref", "--sort=-refname", format, RESTORE_REFERENCES])?.text();
        let fields: Vec<&str> = output.split('\0').collect();
        let point = |[name, contents]: &[&str; 2]| {
            let note: Note = serde_json::from_str(contents.trim()).ok()?;
            Some(note.into_point(name.trim().to_owned()))
        };
        Ok(fields.as_chunks::<2>().0.iter().filter_map(point).collect())
    }

    /// Puts the files of `point` back on the disk. What they have now is saved first. The index and the other files are
    /// not touched.
    pub fn restore(&self, point: &RestorePoint) -> Result<Restored> {
        let saved = self.stored_versions(&format!("{}^{{tree}}", point.reference))?;
        if saved.is_empty() {
            let message = localized("That restore point does not exist any more.", &[]);
            return Err(GitError::with_kind(&["restore"], message, ErrorKind::Other));
        }
        let paths: Vec<&str> = saved.keys().map(String::as_str).collect();
        let now = self.versions_on_disk(&paths, false)?;
        let different = saved.iter().filter(|(path, version)| now.get(*path) != Some(*version));
        let (skipped, wanted): (Vec<_>, Vec<_>) = different.partition(|(path, _)| self.is_place_taken(path));
        let mut restored = Restored {
            files: wanted.len(),
            skipped: skipped.into_iter().map(|(path, _)| path.clone()).collect(),
            before: None,
        };
        if wanted.is_empty() {
            return Ok(restored);
        }
        let paths: Vec<&str> = wanted.iter().map(|(path, _)| path.as_str()).collect();
        restored.before = self.save_paths(RestoreReason::Restore, &paths)?;
        let written: Vec<(&String, &Version)> =
            wanted.iter().filter_map(|(path, version)| Some((*path, version.as_ref()?))).collect();
        if !written.is_empty() {
            let index = Index::new();
            self.fill_index(&index, written.iter().map(|(path, version)| ((*path).clone(), *version)))?;
            let paths: Vec<&str> = written.iter().map(|(path, _)| path.as_str()).collect();
            let input = paths.join("\0").into_bytes();
            self.git_on_index(&index, &["checkout-index", "-f", "-z", "--stdin"], input)?;
        }
        for (path, _) in wanted.iter().filter(|(_, version)| version.is_none()) {
            // Checked: neither it nor its folders are links or folders.
            fs::remove_file(self.path().join(path)).ok();
        }
        Ok(restored)
    }

    /// Saves what is going to be lost and discards it. `None` if there was nothing to save.
    pub fn discard_saving(&self, changes: &[FileChange]) -> Result<Option<RestorePoint>> {
        let point = self.save_restore_point(RestoreReason::Discard, changes)?;
        self.discard(changes)?;
        Ok(point)
    }

    pub fn abort_saving(&self) -> Result<Option<RestorePoint>> {
        let point = self.save_everything(RestoreReason::Abort)?;
        self.abort_operation()?;
        Ok(point)
    }
}

fn not_saved(path: &str) -> GitError {
    let message = localized("Nothing was done: git cannot save {}. Rename it or move it and try again.", &[path]);
    GitError::with_kind(&["update-index"], message, ErrorKind::Other)
}

impl Note {
    fn into_point(self, reference: String) -> RestorePoint {
        let Self { created, reason, branch, files, example } = self;
        RestorePoint { reference, created, reason, branch, files, example }
    }
}
