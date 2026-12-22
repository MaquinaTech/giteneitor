use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::branch::{self, parse_branches};
use crate::i18n::localized;
use crate::status::parse_status;
use crate::{
    Branch, CancelToken, ChangeKind, DiffHunk, DiffLine, ErrorKind, FileChange, FileDiff, GitError, GitOutput,
    GitRunner, LineKind, RepoStatus, RunOptions, discovery, parse_diff, paths, policy, ssh, weburl,
};

/// Fetch and pull are stopped after this long without any output. Long transfers that keep making progress (big
/// fetches, LFS downloads) are never cut.
pub const NETWORK_TIMEOUT: Duration = Duration::from_secs(120);

/// Push is stopped after this long without any output: a `pre-push` hook may run tests or a type check without
/// printing anything for minutes. It can always be cancelled before.
pub const PUSH_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// The app reads by itself: a repository that never answers (a network drive that is gone) must not hold the others.
const READ_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Diffs larger than this are not loaded (`FileDiff::is_too_large`).
pub const MAX_DIFF_BYTES: usize = 4_000_000;

/// For commands that take file paths: names such as `app/[id]/page.tsx` or `:memo.txt` are paths, not globs or
/// pathspec magic.
const LITERAL_PATHS: &[&str] = &["--literal-pathspecs"];

/// Room for paths in one command line. Windows allows 32,767 characters in total.
const MAX_ARGUMENT_BYTES: usize = 24_000;

type Result<T> = std::result::Result<T, GitError>;

/// Which untracked files `status` lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UntrackedFiles {
    /// Every untracked file, also inside untracked folders.
    All,
    /// Untracked folders as a single entry: much cheaper with large untracked trees.
    Normal,
    No,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchResult {
    Switched,
    AlreadyOnBranch,
    NotFound,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeResult {
    UpToDate,
    Merged,
    /// The files with conflicts.
    Conflicts(Vec<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictSide {
    /// The version of the current branch.
    Ours,
    /// The version of the branch being merged.
    Theirs,
}

/// An operation that stopped half-way and must be continued or aborted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Operation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    /// `git am`.
    ApplyMailbox,
}

impl Operation {
    fn command(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
            Self::ApplyMailbox => "am",
        }
    }
}

/// The remote branch that a local one tracks.
struct Upstream {
    remote: String,
    reference: String,
    gone: bool,
    /// Where its commits are pushed: another remote with `remote.pushDefault` or `branch.<name>.pushRemote`.
    push_remote: String,
}

/// High-level git operations on a repository. Cheap to clone.
#[derive(Clone)]
pub struct Repository {
    path: PathBuf,
    runner: GitRunner,
    cancel: CancelToken,
    allowed: Vec<String>,
}

impl Repository {
    pub fn new(path: impl AsRef<Path>, runner: GitRunner) -> Self {
        Self { path: paths::normalize(path.as_ref()), runner, cancel: CancelToken::new(), allowed: Vec::new() }
    }

    /// The same repository, with the `programs` that the user allowed. While it has others no command is run.
    pub fn allowing(&self, programs: Vec<String>) -> Self {
        Self { allowed: programs, ..self.clone() }
    }

    /// The same repository; its commands stop when `cancel` is cancelled.
    pub fn with_cancel(&self, cancel: CancelToken) -> Self {
        Self { cancel, ..self.clone() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn name(&self) -> String {
        discovery::file_name(&self.path)
    }

    pub fn runner(&self) -> &GitRunner {
        &self.runner
    }

    pub(crate) fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }

    /// Runs git with the repository's `core.fsmonitor` policy, before the other global options.
    pub(crate) fn git_with(&self, arguments: &[&str], options: RunOptions) -> Result<GitOutput> {
        // Every time: another program may have changed the configuration.
        let programs = self.programs()?;
        if !programs.is_empty() && programs != self.allowed {
            return Err(GitError::with_kind(arguments, "", ErrorKind::NeedsPermission));
        }
        let mut globals = vec!["-c", policy::option(self)];
        globals.extend(options.globals);
        let options = RunOptions { globals: &globals, cancel: self.cancel.clone(), ..options };
        self.runner.run(arguments, &self.path, options)
    }

    pub(crate) fn git(&self, arguments: &[&str]) -> Result<GitOutput> {
        self.git_with(arguments, RunOptions::default())
    }

    /// Runs a command that only looks at the disk.
    pub(crate) fn read(&self, arguments: &[&str]) -> Result<GitOutput> {
        self.git_with(arguments, RunOptions { offline: true, timeout: Some(READ_TIMEOUT), ..Default::default() })
    }

    /// Like `read`, but returns the output also when git fails.
    pub(crate) fn try_read(&self, arguments: &[&str]) -> Result<GitOutput> {
        let timeout = Some(READ_TIMEOUT);
        self.git_with(arguments, RunOptions { offline: true, allow_failure: true, timeout, ..Default::default() })
    }

    /// Returns the output also when git fails.
    fn try_git(&self, arguments: &[&str]) -> Result<GitOutput> {
        self.git_with(arguments, RunOptions { allow_failure: true, ..Default::default() })
    }

    /// Runs a command that reads its (literal) paths from standard input, so there can be any number of them.
    fn git_on_paths(&self, arguments: &[&str], paths: &[&str]) -> Result<()> {
        let arguments = [arguments, &["--pathspec-from-file=-", "--pathspec-file-nul"]].concat();
        let input = paths.join("\0").into_bytes();
        self.git_with(&arguments, RunOptions { globals: LITERAL_PATHS, input: Some(input), ..Default::default() })?;
        Ok(())
    }

    /// Like `git_on_paths`, for commands that only take paths as arguments: several runs if they do not fit in one.
    fn git_in_batches(&self, arguments: &[&str], paths: &[&str]) -> Result<()> {
        let mut rest = paths;
        while !rest.is_empty() {
            let mut size = 0;
            let fitting = rest.iter().take_while(|path| {
                size += path.len() + 3;
                size <= MAX_ARGUMENT_BYTES
            });
            let (batch, remaining) = rest.split_at(fitting.count().max(1));
            let arguments = [arguments, &["--"], batch].concat();
            self.git_with(&arguments, RunOptions { globals: LITERAL_PATHS, ..Default::default() })?;
            rest = remaining;
        }
        Ok(())
    }

    // MARK: Reading

    /// The programs that git would run just by reading the repository, because its own configuration says so (filters
    /// other than Git LFS). The user has to allow them: see `allowing`.
    pub fn programs(&self) -> Result<Vec<String>> {
        policy::programs(self)
    }

    pub fn status(&self, untracked: UntrackedFiles) -> Result<RepoStatus> {
        let untracked = match untracked {
            UntrackedFiles::All => "--untracked-files=all",
            UntrackedFiles::Normal => "--untracked-files=normal",
            UntrackedFiles::No => "--untracked-files=no",
        };
        let mut arguments = vec!["status", "--porcelain=v2", "--branch", "-z", untracked];
        if !policy::has_submodules(self) {
            arguments.push("--ignore-submodules=dirty");
        }
        let output = match self.read(&arguments) {
            // To pair renames git may need contents that a partial clone lacks.
            Err(error) if error.kind() == ErrorKind::Other && policy::is_partial(self) => {
                arguments.push("--no-renames");
                self.read(&arguments)?
            }
            result => result?,
        };
        let mut status = parse_status(&output.stdout);
        if status.head.upstream_gone && status.head.commit.is_some() {
            // Without its remote branch there is nothing to compare with: count the commits that no remote branch has.
            let count = self.try_read(&["rev-list", "--count", "HEAD", "--not", "--remotes"])?;
            status.head.ahead = count.trimmed().parse().unwrap_or(0);
        }
        Ok(status)
    }

    /// Local and remote branches, most recent first.
    pub fn branches(&self) -> Result<Vec<Branch>> {
        let output =
            self.read(&["for-each-ref", "--sort=-committerdate", branch::FORMAT, "refs/heads", "refs/remotes"])?;
        Ok(parse_branches(&output.text()))
    }

    /// Diff of one file. `staged` chooses between the index and the working tree.
    ///
    /// `None` for conflicted files (use `ConflictFile`) and untracked folders. Diffs larger than `max_bytes` come back
    /// with `is_too_large` and no hunks. Text conversion filters (`diff.*.textconv`) are not run.
    pub fn diff(
        &self, change: &FileChange, staged: bool, context_lines: u32, max_bytes: usize,
    ) -> Result<Option<FileDiff>> {
        if change.is_conflicted() || change.is_directory() {
            return Ok(None);
        }
        if change.is_untracked()
            && !staged
            && let Some(diff) = self.new_file_diff(&change.path, max_bytes)
        {
            return Ok(Some(diff));
        }
        let context = format!("-U{context_lines}");
        let untracked = change.is_untracked() && !staged;
        let what: &[&str] = if untracked {
            &["--no-index"]
        } else if staged {
            &["--cached"]
        } else {
            &[]
        };
        self.file_diff(&[&[context.as_str()], what].concat(), change, None, max_bytes)
    }

    /// A new file is all added lines: it is read directly, without running git. `None` if it cannot be.
    pub(crate) fn new_file_diff(&self, path: &str, max_bytes: usize) -> Option<FileDiff> {
        let file = self.path.join(path);
        if regular_file_size(&file).is_some_and(|size| size > max_bytes as u64) {
            return Some(FileDiff { new_path: Some(path.to_owned()), is_too_large: true, ..Default::default() });
        }
        untracked_diff(&file, path)
    }

    /// The arguments that make a diff the same whatever the user's configuration says.
    fn diff_arguments<'a>(&self, what: &[&'a str], change: &'a FileChange) -> Vec<&'a str> {
        let mut arguments = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--find-renames",
            // Not the submodule's own diff, which would run without these options.
            "--submodule=short",
        ];
        arguments.extend(what);
        if what.contains(&"--no-index") {
            arguments.extend(["--", "/dev/null", &change.path]);
            return arguments;
        }
        if !policy::has_submodules(self) {
            arguments.push("--ignore-submodules=dirty");
        }
        arguments.push("--");
        arguments.extend(change.original_path.as_deref());
        arguments.push(&change.path);
        arguments
    }

    /// The output of `git diff <what>` for one file, cut at `max_bytes`.
    pub(crate) fn raw_diff(
        &self, what: &[&str], change: &FileChange, index: Option<&Path>, max_bytes: usize,
    ) -> Result<GitOutput> {
        let is_outside = what.contains(&"--no-index");
        self.git_with(
            &self.diff_arguments(what, change),
            RunOptions {
                globals: if is_outside { &[] } else { LITERAL_PATHS },
                // `--no-index` exits with 1 when there are differences.
                allow_failure: is_outside,
                offline: true,
                timeout: Some(READ_TIMEOUT),
                max_output_bytes: Some(max_bytes),
                index,
                ..Default::default()
            },
        )
    }

    pub(crate) fn file_diff(
        &self, what: &[&str], change: &FileChange, index: Option<&Path>, max_bytes: usize,
    ) -> Result<Option<FileDiff>> {
        let output = self.raw_diff(what, change, index, max_bytes)?;
        if output.truncated {
            return Ok(Some(FileDiff {
                old_path: Some(change.original_path.as_ref().unwrap_or(&change.path).clone()),
                new_path: Some(change.path.clone()),
                is_too_large: true,
                ..Default::default()
            }));
        }
        // A file that became a link, or the opposite, has two: what is removed and what is added.
        let mut parts = parse_diff(&output.stdout).into_iter();
        let mut diff = parts.next();
        if let Some(diff) = &mut diff {
            for part in parts.filter(|part| part.new_path.as_ref() == Some(&change.path)) {
                diff.new_path = part.new_path;
                diff.new_mode = part.new_mode;
                diff.is_binary |= part.is_binary;
                diff.hunks.extend(part.hunks);
            }
        }
        Ok(diff)
    }

    /// Absolute path of the `.git` folder (also for linked worktrees).
    pub fn git_directory(&self) -> Result<PathBuf> {
        match self.local_git_directory() {
            Some(folder) => Ok(folder),
            None => Ok(self.read(&["rev-parse", "--absolute-git-dir"])?.trimmed().into()),
        }
    }

    /// The `.git` folder read from disk, without running git. In linked worktrees and submodules `.git` is a
    /// `gitdir: <path>` file. `None` if it cannot be resolved that way.
    pub fn local_git_directory(&self) -> Option<PathBuf> {
        let dot_git = self.path.join(".git");
        if fs::metadata(&dot_git).ok()?.is_dir() {
            return Some(dot_git);
        }
        let content = paths::read_small(&dot_git)?;
        Some(paths::resolve(content.lines().next()?.strip_prefix("gitdir:")?.trim(), &self.path))
    }

    /// The folder with the objects, refs and config shared by all worktrees of the repository (`<gitdir>/commondir`),
    /// read from disk. Equal to `local_git_directory()` outside linked worktrees.
    pub fn local_common_git_directory(&self) -> Option<PathBuf> {
        let git_directory = self.local_git_directory()?;
        match paths::read_small(&git_directory.join("commondir")) {
            Some(path) if !path.trim().is_empty() => Some(paths::resolve(path.trim(), &git_directory)),
            _ => Some(git_directory),
        }
    }

    /// Current branch name, read from `HEAD` without running git when possible. `None` when detached.
    pub fn current_branch_name(&self) -> Result<Option<String>> {
        let head = self.local_git_directory().and_then(|folder| paths::read_small(&folder.join("HEAD")));
        if let Some(head) = head {
            let head = head.trim();
            match head.strip_prefix("ref: refs/heads/") {
                // Other ref backends (reftable) keep this placeholder in `HEAD`.
                Some(".invalid") => {}
                Some(name) => return Ok(Some(name.to_owned())),
                // Detached: a commit hash.
                None if !head.starts_with("ref:") => return Ok(None),
                None => {}
            }
        }
        let output = self.try_read(&["symbolic-ref", "--quiet", "--short", "HEAD"])?;
        Ok(Some(output.trimmed()).filter(|name| output.success() && !name.is_empty()))
    }

    pub fn remotes(&self) -> Result<Vec<String>> {
        Ok(self.read(&["remote"])?.text().lines().map(str::to_owned).collect())
    }

    /// The remote the repository works with: the current branch's upstream remote, else `origin`, else the first one.
    /// `None` without remotes. Used for the default branch, the web page and a branch's first push.
    pub fn main_remote(&self) -> Result<Option<String>> {
        let remotes = self.remotes()?;
        if remotes.is_empty() {
            return Ok(None);
        }
        let upstream = match self.current_branch_name()? {
            Some(branch) => self.upstream(&branch)?,
            None => None,
        };
        Ok(choose_main_remote(upstream.as_ref().map(|upstream| upstream.remote.as_str()), &remotes))
    }

    /// The remote's default branch (`main`, `develop`…), from `refs/remotes/<remote>/HEAD`. Without it, `main` or
    /// `master` if one exists on the remote or locally; otherwise `None`.
    pub fn default_branch(&self, remote: &str) -> Result<Option<String>> {
        let head = self.try_read(&["symbolic-ref", "--quiet", "--short", &format!("refs/remotes/{remote}/HEAD")])?;
        if head.success()
            && let Some(name) = head.trimmed().strip_prefix(&format!("{remote}/"))
            && !name.is_empty()
        {
            return Ok(Some(name.to_owned()));
        }
        let candidates = [
            format!("refs/remotes/{remote}/main"),
            format!("refs/remotes/{remote}/master"),
            "refs/heads/main".to_owned(),
            "refs/heads/master".to_owned(),
        ];
        let mut arguments = vec!["for-each-ref", "--format=%(refname)"];
        arguments.extend(candidates.iter().map(String::as_str));
        let output = self.read(&arguments)?.text();
        let found = candidates.iter().find(|candidate| output.lines().any(|line| line == *candidate));
        Ok(found.and_then(|reference| reference.rsplit('/').next()).map(str::to_owned))
    }

    /// `https` web address of the repository (GitHub, Bitbucket…), derived from the remote. SSH host aliases
    /// (`Host github-work` in `~/.ssh/config`) are resolved to their real host name with `ssh -G`.
    pub fn web_url(&self, remote: &str) -> Result<Option<String>> {
        let output = self.try_read(&["remote", "get-url", "--end-of-options", remote])?;
        if !output.success() {
            return Ok(None);
        }
        let address = output.trimmed();
        let resolved = weburl::ssh_host(&address).and_then(|host| ssh::host_name(&host, self.runner.environment()));
        Ok(weburl::web_url(&address, |_| resolved.clone()))
    }

    /// Address to open a pull request (merge request on GitLab) for `branch`; `None` on unknown hosts.
    pub fn pull_request_url(&self, branch: &str, remote: &str) -> Result<Option<String>> {
        Ok(self.web_url(remote)?.and_then(|web| weburl::pull_request_url(&web, branch)))
    }

    /// Ignored folders (`node_modules`, `dist`, `.next`…), relative to the repository root and without a trailing
    /// slash. Changes inside them never affect `status`, so `RepoWatcher` can skip them.
    pub fn ignored_directories(&self) -> Result<Vec<String>> {
        let output =
            self.read(&["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"])?.text();
        Ok(output.split('\0').filter_map(|path| path.strip_suffix('/')).map(str::to_owned).collect())
    }

    // MARK: Changes

    pub fn stage(&self, paths: &[&str]) -> Result<()> {
        // A deleted file whose place was taken by a folder: `git add` would add what the folder contains.
        let (folders, mut paths): (Vec<&str>, Vec<&str>) =
            paths.iter().partition(|path| !path.ends_with('/') && is_folder(&self.path.join(path)));
        let submodules = self.submodules_among(&folders)?;
        let (submodules, replaced): (Vec<&str>, Vec<&str>) =
            folders.into_iter().partition(|path| submodules.contains(*path));
        paths.extend(submodules);
        self.git_in_batches(&["rm", "--cached", "-q"], &replaced)?;
        if paths.is_empty() { Ok(()) } else { self.git_on_paths(&["add"], &paths) }
    }

    /// Those of `paths` that are submodules for git.
    fn submodules_among(&self, paths: &[&str]) -> Result<HashSet<String>> {
        if paths.is_empty() {
            return Ok(HashSet::new());
        }
        let links = |output: String| -> Vec<String> {
            let links = output.split('\0').filter(|record| record.starts_with("160000 "));
            links.filter_map(|record| Some(record.split_once('\t')?.1.to_owned())).collect()
        };
        Ok(links(self.read(&["ls-files", "--stage", "-z"])?.text()).into_iter().collect())
    }

    /// Stages every change, except untracked folders that are git repositories themselves (an agent's clone inside the
    /// project): adding one would commit it as a bare commit pointer. Returns the ones left out.
    pub fn stage_all(&self) -> Result<Vec<String>> {
        self.stage_everything(&self.status(UntrackedFiles::All)?)
    }

    fn stage_everything(&self, status: &RepoStatus) -> Result<Vec<String>> {
        let nested: Vec<String> = status
            .changes
            .iter()
            .filter(|change| {
                let is_new = change.is_untracked() && change.is_directory()
                    // It took the place of a file.
                    || matches!(change.unstaged, Some(ChangeKind::Deleted | ChangeKind::TypeChanged));
                is_new && self.path.join(&change.path).join(".git").exists()
            })
            .map(|change| change.path.trim_end_matches('/').to_owned())
            .collect();
        // `exclude` and `literal` magic: names with `*` or `[` are not patterns.
        let excluded: Vec<String> = nested.iter().map(|path| format!(":(exclude,literal){path}")).collect();
        let mut arguments = vec!["add", "--all"];
        if !excluded.is_empty() {
            arguments.extend(["--", "."]);
            arguments.extend(excluded.iter().map(String::as_str));
        }
        self.git(&arguments)?;
        Ok(nested)
    }

    /// Unstages `changes`, including the original path of renames.
    pub fn unstage(&self, changes: &[FileChange]) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let paths: Vec<&str> = changes
            .iter()
            .flat_map(|change| {
                // The original of a copy may have staged changes of its own.
                let original = change.original_path.as_deref().filter(|_| change.staged != Some(ChangeKind::Copied));
                [Some(change.path.as_str()), original]
            })
            .flatten()
            .collect();
        if self.has_commits()? {
            self.git_on_paths(&["restore", "--staged"], &paths)
        } else {
            // Forced: git refuses if the file was edited after staging it, but with `--cached` nothing is lost.
            self.git_in_batches(&["rm", "--cached", "-r", "-q", "-f"], &paths)
        }
    }

    /// Unstages the files at `paths`. A staged rename listed by its new path also gets the deletion of its original
    /// path unstaged (this costs one `status`; `unstage` avoids it).
    pub fn unstage_paths(&self, paths: &[&str]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let requested: HashSet<&str> = paths.iter().copied().collect();
        let mut changes: Vec<FileChange> = paths.iter().map(|path| FileChange::new(*path, None, None)).collect();
        let renames = self.status(UntrackedFiles::No)?.changes.into_iter();
        changes.extend(
            renames.filter(|change| change.original_path.is_some() && requested.contains(change.path.as_str())),
        );
        self.unstage(&changes)
    }

    pub fn unstage_all(&self) -> Result<()> {
        if self.has_commits()? {
            self.git(&["reset", "-q"])?;
        } else {
            self.git(&["rm", "--cached", "-r", "-q", "-f", "--ignore-unmatch", "."])?;
        }
        Ok(())
    }

    /// Discards unstaged changes. Untracked files are deleted. Untracked folders (nested repositories) are never
    /// deleted, nor what took the place of a deleted file: the other changes are discarded and then an error lists them.
    pub fn discard(&self, changes: &[FileChange]) -> Result<()> {
        // `git add --intent-to-add` lists a new file without its content: restoring it would leave it empty.
        let is_intended = |change: &FileChange| {
            matches!(change.unstaged, Some(ChangeKind::Added | ChangeKind::Renamed | ChangeKind::Copied))
        };
        let paths = |wanted: &dyn Fn(&FileChange) -> bool| -> Vec<&str> {
            changes.iter().filter(|change| wanted(change)).map(|change| change.path.as_str()).collect()
        };
        let mut tracked = paths(&|change| !change.is_untracked() && !is_intended(change));
        let intended = paths(&is_intended);
        let mut untracked = paths(&|change| change.is_untracked() && !change.is_directory());
        let nested = paths(&|change| change.is_untracked() && change.is_directory());
        let renamed = changes.iter().filter(|change| change.unstaged == Some(ChangeKind::Renamed));
        tracked.extend(renamed.filter_map(|change| change.original_path.as_deref()));
        // A folder in the place of a deleted file may be a repository too.
        let is_submodule = |change: &FileChange| {
            change.unstaged == Some(ChangeKind::Modified) && self.path.join(&change.path).join(".git").exists()
        };
        let submodules: HashSet<&str> = paths(&is_submodule).into_iter().collect();
        let (replaced, tracked): (Vec<&str>, Vec<&str>) =
            tracked.into_iter().partition(|path| !submodules.contains(path) && self.is_place_taken(path));
        if !tracked.is_empty() {
            self.git_on_paths(&["restore", "--worktree"], &tracked)?;
        }
        self.git_in_batches(&["rm", "--cached", "-q", "-f"], &intended)?;
        untracked.extend(intended);
        self.git_in_batches(&["clean", "-f", "-q"], &untracked)?;
        if !replaced.is_empty() {
            let message = localized("Not restored, to keep what is in their place now: {}", &[&replaced.join(", ")]);
            return Err(GitError::with_kind(&["restore"], message, ErrorKind::Other));
        }
        if !nested.is_empty() {
            let message = localized("Not deleted because they are nested repositories: {}", &[&nested.join(", ")]);
            return Err(GitError::with_kind(&["clean"], message, ErrorKind::Other));
        }
        Ok(())
    }

    /// `path` is a folder now, or something that is not a folder is where one of its folders was: restoring the file would
    /// delete it.
    pub(crate) fn is_place_taken(&self, path: &str) -> bool {
        let file = self.path.join(path);
        let mut parents = file.ancestors().skip(1).take_while(|folder| *folder != self.path);
        is_folder(&file) || parents.any(|folder| fs::symlink_metadata(folder).is_ok_and(|data| !data.is_dir()))
    }

    /// Commits what the user saw in `seen`: what was staged or, with nothing staged, everything, except nested
    /// repositories, which are returned. If another program changed the branch or the files in the meantime, nothing is
    /// committed.
    pub fn commit_seen(&self, message: &str, seen: &RepoStatus) -> Result<Vec<String>> {
        let now = self.status(UntrackedFiles::All)?;
        let staged = |status: &RepoStatus| -> Vec<(String, Option<String>, Option<ChangeKind>)> {
            let entry = |change: &FileChange| (change.path.clone(), change.original_path.clone(), change.staged);
            status.staged().map(entry).collect()
        };
        let everything = seen.staged().next().is_none();
        let is_same = if everything { now.changes == seen.changes } else { staged(&now) == staged(seen) }
            && now.staged_contents == seen.staged_contents;
        if now.head.branch != seen.head.branch || !is_same {
            let message =
                "Not committed: another program has changed the files or the branch. Check them and try again.";
            return Err(GitError::with_kind(&["commit"], localized(message, &[]), ErrorKind::Other));
        }
        let left_out = if everything { self.stage_everything(&now)? } else { Vec::new() };
        self.commit(message)?;
        Ok(left_out)
    }

    /// Commits with the message exactly as the user wrote it (only surrounding blank lines and trailing spaces are
    /// trimmed; lines starting with `#` are kept).
    pub fn commit(&self, message: &str) -> Result<()> {
        let input = Some(message.as_bytes().to_vec());
        self.git_with(&["commit", "--cleanup=whitespace", "-F", "-"], RunOptions { input, ..Default::default() })?;
        Ok(())
    }

    fn has_commits(&self) -> Result<bool> {
        self.reference_exists("HEAD")
    }

    pub(crate) fn reference_exists(&self, reference: &str) -> Result<bool> {
        Ok(self.try_read(&["rev-parse", "-q", "--verify", "--end-of-options", reference])?.success())
    }

    // MARK: Branches

    /// Switches to a branch. For a remote branch without a local one, creates the local branch tracking it.
    pub fn checkout(&self, branch: &Branch) -> Result<()> {
        if branch.is_remote() && !self.reference_exists(&format!("refs/heads/{}", branch.local_name()))? {
            self.git(&["switch", "--track", "--end-of-options", &branch.name])?;
            return Ok(());
        }
        self.checkout_named(branch.local_name())
    }

    pub fn checkout_named(&self, name: &str) -> Result<()> {
        self.git(&["switch", "--end-of-options", name])?;
        Ok(())
    }

    /// Switches to branch `name` if it exists locally or on a remote (then creating the local branch tracking it,
    /// preferring `origin`). Meant to switch many repositories to the same branch, so it avoids `status`.
    pub fn switch_to_branch(&self, name: &str) -> Result<SwitchResult> {
        if self.current_branch_name()?.as_deref() == Some(name) {
            return Ok(SwitchResult::AlreadyOnBranch);
        }
        if self.reference_exists(&format!("refs/heads/{name}"))? {
            self.checkout_named(name)?;
            return Ok(SwitchResult::Switched);
        }
        let output = self.read(&["for-each-ref", branch::FORMAT, &format!("refs/remotes/*/{name}")])?;
        let remotes = parse_branches(&output.text());
        let mut candidates = remotes.iter().filter(|branch| branch.local_name() == name);
        let origin = candidates.clone().find(|branch| branch.remote() == Some("origin"));
        let Some(remote) = origin.or_else(|| candidates.next()) else { return Ok(SwitchResult::NotFound) };
        self.git(&["switch", "--track", "--end-of-options", &remote.name])?;
        Ok(SwitchResult::Switched)
    }

    /// Creates branch `name` from `start` (or HEAD) and switches to it. It never tracks `start`: the first push
    /// publishes it under its own name.
    pub fn create_branch(&self, name: &str, start: Option<&str>) -> Result<()> {
        let mut arguments = vec!["switch", "--no-track", "-c", name];
        if let Some(start) = start {
            arguments.extend(["--end-of-options", start]);
        }
        self.git(&arguments)?;
        Ok(())
    }

    // MARK: Remote

    pub fn fetch(&self) -> Result<()> {
        let options = RunOptions { idle_timeout: Some(NETWORK_TIMEOUT), ..Default::default() };
        self.git_with(&["fetch", "--all", "--prune", "--progress"], options)?;
        Ok(())
    }

    /// Honours `pull.rebase` and `branch.<name>.rebase` when configured; otherwise integrates with a merge. If it stops
    /// on conflicts, `operation_in_progress()` tells which operation to continue or abort.
    pub fn pull(&self) -> Result<()> {
        let configured = self.try_read(&["config", "--get", "pull.rebase"])?.success();
        // `-c pull.rebase=false` instead of `--no-rebase`: a per-branch `branch.<name>.rebase` still wins.
        let globals: &[&str] = if configured { &[] } else { &["-c", "pull.rebase=false"] };
        let options = RunOptions { globals, idle_timeout: Some(NETWORK_TIMEOUT), ..Default::default() };
        self.git_with(&["pull", "--no-edit", "--progress"], options)?;
        Ok(())
    }

    /// Pushes the current branch. When it has no upstream, its upstream has another name (a branch created from
    /// `origin/main` with tracking) or its remote branch was deleted, it is published under its own name and starts
    /// tracking that. Without an upstream it goes to `main_remote()`.
    pub fn push(&self) -> Result<()> {
        let Some(branch) = self.current_branch_name()? else {
            let message = localized("Detached HEAD: there is no branch to push.", &[]);
            return Err(GitError::with_kind(&["push"], message, ErrorKind::Other));
        };
        self.push_branch(&branch)
    }

    /// Like `push`, for the branch that the user saw: nothing is pushed if it is not the current one any more.
    pub fn push_branch(&self, branch: &str) -> Result<()> {
        if self.current_branch_name()?.as_deref() != Some(branch) {
            let message = localized("Not pushed: the current branch is no longer {}.", &[branch]);
            return Err(GitError::with_kind(&["push"], message, ErrorKind::Other));
        }
        let reference = format!("refs/heads/{branch}");
        let upstream = self.upstream(branch)?;
        if let Some(upstream) = upstream.as_ref().filter(|upstream| upstream.reference == reference && !upstream.gone) {
            // Named, so that `push.default=matching` does not push other branches too. Its destination is still the one
            // of `remote.<name>.push`, if there is any.
            return self.push_to(&upstream.push_remote, &[], &reference);
        }
        let current = upstream.as_ref().map(|upstream| upstream.remote.as_str());
        let remote = choose_main_remote(current, &self.remotes()?).unwrap_or_else(|| "origin".to_owned());
        let refspec = format!("{reference}:{reference}");
        self.push_to(&remote, &["--set-upstream"], &refspec)
    }

    fn push_to(&self, remote: &str, more: &[&str], refspec: &str) -> Result<()> {
        // A mirror takes every branch or none: only this one is pushed.
        let key = format!("remote.{remote}.mirror");
        let is_mirror = self.try_read(&["config", "--type=bool", "--get", &key])?.trimmed() == "true";
        let no_mirror = format!("{key}=false");
        let globals: &[&str] = if is_mirror { &["-c", &no_mirror] } else { &[] };
        let arguments = [&["push", "--progress"], more, &["--end-of-options", remote, refspec]].concat();
        self.git_with(&arguments, RunOptions { globals, idle_timeout: Some(PUSH_TIMEOUT), ..Default::default() })?;
        Ok(())
    }

    /// What the branch tracks; `None` without an upstream or when it tracks a local branch.
    fn upstream(&self, branch: &str) -> Result<Option<Upstream>> {
        let output = self.read(&[
            "for-each-ref",
            "--format=%(upstream:remotename)%00%(upstream:remoteref)%00%(upstream:track,nobracket)%00%(push:remotename)",
            &format!("refs/heads/{branch}"),
        ])?;
        let text = output.text();
        let fields: Vec<&str> = text.trim_end_matches(['\n', '\r']).split('\0').collect();
        Ok(match fields.as_slice() {
            &[remote, reference, track, push] if !remote.is_empty() && remote != "." && !reference.is_empty() => {
                let push_remote = if push.is_empty() { remote } else { push }.to_owned();
                let gone = track == "gone";
                Some(Upstream { remote: remote.to_owned(), reference: reference.to_owned(), gone, push_remote })
            }
            _ => None,
        })
    }

    // MARK: Merge and other operations

    /// Merges `reference` (e.g. `origin/main`) into the current branch.
    pub fn merge(&self, reference: &str) -> Result<MergeResult> {
        // Otherwise the conflicts of the operation already in progress would look like this merge's.
        if self.operation_in_progress()?.is_some() {
            let message =
                localized("A merge, rebase or similar operation is in progress. Finish or abort it first.", &[]);
            return Err(GitError::with_kind(&["merge", reference], message, ErrorKind::OperationInProgress));
        }
        let output = self.try_git(&["merge", "--no-edit", "--end-of-options", reference])?;
        if output.success() {
            let up_to_date = output.text().contains("Already up to date");
            return Ok(if up_to_date { MergeResult::UpToDate } else { MergeResult::Merged });
        }
        let conflicts: Vec<String> =
            self.status(UntrackedFiles::No)?.conflicted().map(|change| change.path.clone()).collect();
        if conflicts.is_empty() {
            let message = format!("{}\n{}", output.stderr, output.text());
            return Err(GitError::new(&["merge", reference], output.exit_code, message));
        }
        Ok(MergeResult::Conflicts(conflicts))
    }

    /// Resolves a conflict by keeping one side's whole version. If that side deleted the file, resolving means
    /// accepting the deletion.
    pub fn resolve(&self, path: &str, side: ConflictSide) -> Result<()> {
        let git =
            |arguments: &[&str]| self.git_with(arguments, RunOptions { globals: LITERAL_PATHS, ..Default::default() });
        // Index stages of the conflicted file: 1 base, 2 ours, 3 theirs. Records are `mode hash stage\tpath`.
        let entries = git(&["ls-files", "-u", "-z", "--", path])?.text();
        let stages: Vec<&str> =
            entries.split('\0').filter_map(|record| record.split_once('\t')?.0.rsplit(' ').next()).collect();
        let (wanted, option) = match side {
            ConflictSide::Ours => ("2", "--ours"),
            ConflictSide::Theirs => ("3", "--theirs"),
        };
        if stages.contains(&wanted) {
            git(&["checkout", option, "--", path])?;
        } else if !stages.is_empty() {
            git(&["rm", "-q", "--", path])?;
            return Ok(());
        }
        git(&["add", "--", path])?;
        Ok(())
    }

    /// The operation in progress, read from the `.git` folder.
    pub fn operation_in_progress(&self) -> Result<Option<Operation>> {
        Ok(operation_in(&self.git_directory()?))
    }

    /// Continues the operation in progress once its conflicts are resolved (a merge is committed with its default
    /// message).
    pub fn continue_operation(&self) -> Result<()> {
        match self.operation_in_progress()? {
            // Without the comments that list the conflicts.
            Some(Operation::Merge) => self.git(&["commit", "--no-edit", "--cleanup=strip"])?,
            Some(operation) => self.git(&[operation.command(), "--continue"])?,
            None => return Err(no_operation()),
        };
        Ok(())
    }

    /// Aborts the operation in progress, going back to the state before it started.
    pub fn abort_operation(&self) -> Result<()> {
        let operation = self.operation_in_progress()?.ok_or_else(no_operation)?;
        self.git(&[operation.command(), "--abort"])?;
        Ok(())
    }
}

fn no_operation() -> GitError {
    GitError::with_kind(&["status"], localized("There is no operation in progress.", &[]), ErrorKind::Other)
}

pub(crate) fn choose_main_remote(upstream: Option<&str>, remotes: &[String]) -> Option<String> {
    let exists = |name: &str| remotes.iter().any(|remote| remote == name);
    match upstream {
        Some(upstream) if exists(upstream) => Some(upstream.to_owned()),
        _ if exists("origin") => Some("origin".to_owned()),
        _ => remotes.first().cloned(),
    }
}

pub(crate) fn operation_in(git_directory: &Path) -> Option<Operation> {
    let exists = |name: &str| git_directory.join(name).exists();
    if exists("rebase-merge") {
        Some(Operation::Rebase)
    } else if exists("rebase-apply") {
        Some(if exists("rebase-apply/applying") { Operation::ApplyMailbox } else { Operation::Rebase })
    } else if exists("MERGE_HEAD") {
        Some(Operation::Merge)
    } else if exists("CHERRY_PICK_HEAD") {
        Some(Operation::CherryPick)
    } else if exists("REVERT_HEAD") {
        Some(Operation::Revert)
    } else {
        // A multi-commit cherry-pick or revert that stopped between commits.
        let todo = paths::read_small(&git_directory.join("sequencer/todo"))?;
        Some(if todo.starts_with("revert") { Operation::Revert } else { Operation::CherryPick })
    }
}

/// Not a link to one.
fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// The size of a regular file; `None` for anything else, symbolic links included.
fn regular_file_size(file: &Path) -> Option<u64> {
    fs::symlink_metadata(file).ok().filter(fs::Metadata::is_file).map(|metadata| metadata.len())
}

/// Diff of an untracked file read from disk. `None` if it is not a regular file or cannot be read (git is used then).
pub(crate) fn untracked_diff(file: &Path, path: &str) -> Option<FileDiff> {
    regular_file_size(file)?;
    let data = fs::read(file).ok()?;
    let mut diff = FileDiff { new_path: Some(path.to_owned()), ..Default::default() };
    if data.iter().take(8000).any(|&byte| byte == 0) {
        diff.is_binary = true;
        return Some(diff);
    }
    if data.is_empty() {
        return Some(diff);
    }
    let content = data.strip_suffix(b"\n");
    let mut lines: Vec<DiffLine> = content
        .unwrap_or(&data)
        .split(|&byte| byte == b'\n')
        .zip(1..)
        .map(|(line, number)| DiffLine {
            kind: LineKind::Added,
            text: String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line)).into_owned(),
            old_number: None,
            new_number: Some(number),
        })
        .collect();
    let new_count = lines.len() as u32;
    if content.is_none() {
        let text = "\\ No newline at end of file".to_owned();
        lines.push(DiffLine { kind: LineKind::NoNewline, text, old_number: None, new_number: None });
    }
    let range = if new_count == 1 { "+1".to_owned() } else { format!("+1,{new_count}") };
    diff.hunks.push(DiffHunk {
        header: format!("@@ -0,0 {range} @@"),
        old_start: 0,
        old_count: 0,
        new_start: 1,
        new_count,
        lines,
    });
    Some(diff)
}
