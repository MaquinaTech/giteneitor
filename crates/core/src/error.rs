use std::fmt;
use std::time::Duration;

use crate::i18n::localized;

/// What went wrong, as far as the app can act on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The server rejected the push (e.g. a protected branch).
    PushRejectedByServer,
    /// The remote has commits that are not in the local branch.
    PushNeedsPull,
    /// SSH key, permissions or credentials.
    Authentication,
    /// The remote repository does not exist or is not accessible.
    RemoteRepositoryNotFound,
    /// The remote cannot be reached.
    Network,
    /// Local changes that the operation would overwrite.
    LocalChangesWouldBeOverwritten,
    /// The branches diverged and git does not know how to integrate them.
    DivergentBranches,
    /// The operation left conflicts, or there are unresolved conflicts.
    Conflicts,
    /// A merge, rebase, cherry-pick or revert is already in progress.
    OperationInProgress,
    /// Nothing to commit.
    NothingToCommit,
    /// A hook (husky, lint-staged…) rejected the operation.
    HookFailed,
    /// The command exceeded its time limit.
    Timeout,
    /// The user stopped the command.
    Cancelled,
    /// The repository's own configuration runs programs that the user has not allowed (`Repository::programs`).
    NeedsPermission,
    Other,
}

/// A failed git command, with a readable explanation for the UI (its `Display`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitError {
    pub arguments: Vec<String>,
    pub exit_code: i32,
    pub stderr: String,
    /// Set when the app itself detected the problem; otherwise the kind comes from git's message.
    detected_kind: Option<ErrorKind>,
    /// For a timeout: the seconds git ran without printing anything before it was stopped. `None` when a limit on
    /// the total time was hit instead.
    silent_seconds: Option<u64>,
}

impl GitError {
    pub fn new(arguments: &[&str], exit_code: i32, stderr: impl Into<String>) -> Self {
        Self {
            arguments: arguments.iter().map(|&argument| argument.to_owned()).collect(),
            exit_code,
            stderr: stderr.into(),
            detected_kind: None,
            silent_seconds: None,
        }
    }

    pub(crate) fn with_kind(arguments: &[&str], stderr: impl Into<String>, kind: ErrorKind) -> Self {
        Self { detected_kind: Some(kind), ..Self::new(arguments, 1, stderr) }
    }

    /// git was stopped by a time limit: `silence` is the idle limit that fired, or `None` for a total one.
    pub(crate) fn timed_out(arguments: &[&str], silence: Option<Duration>) -> Self {
        Self {
            detected_kind: Some(ErrorKind::Timeout),
            silent_seconds: silence.map(|limit| limit.as_secs()),
            ..Self::new(arguments, -1, "")
        }
    }

    pub(crate) fn cancelled(arguments: &[&str]) -> Self {
        Self { detected_kind: Some(ErrorKind::Cancelled), ..Self::new(arguments, -1, "") }
    }

    pub fn kind(&self) -> ErrorKind {
        self.detected_kind.unwrap_or_else(|| classify(&self.stderr))
    }

    /// The user stopped the command: there is nothing to report.
    pub fn is_cancelled(&self) -> bool {
        self.detected_kind == Some(ErrorKind::Cancelled)
    }

    /// git's original message, without progress lines or surrounding whitespace.
    pub fn details(&self) -> String {
        without_progress(&self.stderr).trim().to_owned()
    }
}

impl std::error::Error for GitError {}

impl fmt::Display for GitError {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let text = match self.kind() {
            ErrorKind::PushRejectedByServer => {
                localized("The server rejected the push. The branch may be protected.", &[])
            }
            ErrorKind::PushNeedsPull => localized("The remote has changes you don't have. Pull before pushing.", &[]),
            ErrorKind::Authentication => {
                localized("Could not authenticate with the remote. Check your SSH key or credentials.", &[])
            }
            ErrorKind::RemoteRepositoryNotFound => {
                localized("The remote repository was not found, or you don't have access to it.", &[])
            }
            ErrorKind::Network => localized("Could not connect to the remote.", &[]),
            ErrorKind::LocalChangesWouldBeOverwritten => {
                localized("You have local changes that would be lost. Commit or discard them first.", &[])
            }
            ErrorKind::DivergentBranches => localized("Your branch and the remote one have diverged.", &[]),
            ErrorKind::Conflicts => localized("There are conflicts to resolve.", &[]),
            ErrorKind::OperationInProgress => {
                localized("A merge, rebase or similar operation is in progress. Finish or abort it first.", &[])
            }
            ErrorKind::NothingToCommit => localized("There are no staged changes to commit.", &[]),
            ErrorKind::HookFailed => localized("A git hook rejected the operation. Check the details.", &[]),
            ErrorKind::Cancelled => localized("The operation was cancelled.", &[]),
            ErrorKind::NeedsPermission => localized("Needs your permission.", &[]),
            // Honest about the cause: the remote may be slow, but so may a pre-push hook running the tests quietly.
            ErrorKind::Timeout => match self.silent_seconds {
                Some(seconds) if seconds >= 60 => localized(
                    "git produced no output for {} minutes and was stopped. A slow hook or the network may be the cause.",
                    &[&(seconds / 60).to_string()],
                ),
                Some(seconds) => localized(
                    "git produced no output for {} seconds and was stopped. A slow hook or the network may be the cause.",
                    &[&seconds.to_string()],
                ),
                None => localized("git took too long and was stopped.", &[]),
            },
            ErrorKind::Other => {
                let details = self.details();
                if details.is_empty() {
                    let command = self.arguments.first().map_or("", String::as_str);
                    localized("git {} failed (code {}).", &[command, &self.exit_code.to_string()])
                } else {
                    details
                }
            }
        };
        formatter.write_str(&text)
    }
}

/// Classifies git's (English, `LC_MESSAGES=C`) output. The phrases are git's own wording, so branch or file names
/// echoed in a message (`fix-conflict-x`) do not change the result. The first group that matches wins.
pub(crate) fn classify(stderr: &str) -> ErrorKind {
    let text = stderr.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));

    if has(&[
        "husky - ",
        "hook exited with error",
        "pre-commit hook",
        "commit-msg hook",
        "pre-push hook",
        "lint-staged failed",
    ]) {
        return ErrorKind::HookFailed;
    }
    if has(&["pre-receive hook declined", "protected branch", "[remote rejected]"]) {
        return ErrorKind::PushRejectedByServer;
    }
    if has(&[
        "(fetch first)",
        "(non-fast-forward)",
        "updates were rejected because",
        "tip of your current branch is behind",
    ]) {
        return ErrorKind::PushNeedsPull;
    }
    if has(&["repository not found", "does not appear to be a git repository"])
        || contains_around(&text, "repository '", |character| character != '\'', "' not found")
    {
        return ErrorKind::RemoteRepositoryNotFound;
    }
    if has(&[
        "permission denied (publickey",
        "authentication failed",
        "could not read username",
        "could not read password",
        "host key verification failed",
        "access denied",
        "requested url returned error: 401",
        "requested url returned error: 403",
    ]) || contains_around(&text, "permission to ", |character| !character.is_whitespace(), " denied")
    {
        return ErrorKind::Authentication;
    }
    if has(&[
        "could not resolve host",
        "connection timed out",
        "operation timed out",
        "network is unreachable",
        "connection refused",
        "connection reset",
        "failed to connect to",
        "could not read from remote repository",
    ]) {
        return ErrorKind::Network;
    }
    if has(&[
        "would be overwritten",
        "please commit your changes or stash them",
        "cannot pull with rebase: you have unstaged changes",
        "your index contains uncommitted changes",
    ]) {
        return ErrorKind::LocalChangesWouldBeOverwritten;
    }
    if has(&[
        "divergent branches",
        "need to specify how to reconcile",
        "diverging branches",
        "not possible to fast-forward",
    ]) {
        return ErrorKind::DivergentBranches;
    }
    if has(&[
        "conflict (",
        "automatic merge failed",
        "fix conflicts and then",
        "resolve all conflicts manually",
        "needs merge",
        "unmerged files",
        "you need to resolve your current index first",
    ]) {
        return ErrorKind::Conflicts;
    }
    if has(&[
        "you have not concluded your merge",
        "merge_head exists",
        "already a rebase-merge directory",
        "already a rebase-apply directory",
        "cherry-pick or revert is already in progress",
        "in the middle of an am session",
    ]) {
        return ErrorKind::OperationInProgress;
    }
    if has(&["nothing to commit", "no changes added to commit", "nothing added to commit"]) {
        return ErrorKind::NothingToCommit;
    }
    ErrorKind::Other
}

/// Whether `text` has `before`, any run of `middle` characters and `after`, together and in that order.
fn contains_around(text: &str, before: &str, middle: fn(char) -> bool, after: &str) -> bool {
    text.match_indices(before)
        .any(|(index, _)| text[index + before.len()..].trim_start_matches(middle).starts_with(after))
}

/// Removes transfer progress (`Receiving objects: 45% (…)\r…`), which commands run with `--progress` print to
/// stderr. Of each `\r`-rewritten line only its final state is kept.
pub(crate) fn without_progress(text: &str) -> String {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.rsplit('\r').find(|state| !state.is_empty()).unwrap_or(""))
        .filter(|line| !is_progress(line))
        .collect();
    lines.join("\n")
}

fn is_progress(line: &str) -> bool {
    const STARTS: [&str; 13] = [
        "Enumerating objects",
        "Counting objects",
        "Compressing objects",
        "Writing objects",
        "Receiving objects",
        "Resolving deltas",
        "Unpacking objects",
        "Delta compression",
        "Checking connectivity",
        "Updating files",
        "Uploading LFS objects",
        "Downloading LFS objects",
        "Filtering content",
    ];
    let line = line.strip_prefix("remote: ").unwrap_or(line);
    STARTS.iter().any(|start| line.starts_with(start))
        || line.strip_prefix("Total ").is_some_and(|rest| rest.starts_with(|first: char| first.is_ascii_digit()))
}
