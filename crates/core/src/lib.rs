//! Giteneitor's git engine: runs the user's own `git`, reads its output and watches repositories for changes.
//!
//! The calls block; run them on a background thread. Anything slow can be stopped from another thread with a
//! [`CancelToken`] (see [`Repository::with_cancel`]).

mod branch;
mod conflict;
mod diff;
mod discovery;
mod environment;
mod error;
mod fsmonitor;
mod fuzzy;
mod i18n;
mod paths;
mod process;
mod repository;
mod runner;
mod shell;
mod ssh;
mod status;
mod watcher;
mod weburl;

#[cfg(test)]
mod tests;

pub use branch::{Branch, ProtectedBranches};
pub use conflict::{Choice, ConflictBlock, ConflictFile, Segment};
pub use diff::{DiffHunk, DiffLine, FileDiff, LineKind, parse_diff};
pub use discovery::{DiscoveredRepo, scan, scan_roots};
pub use environment::Environment;
pub use error::{ErrorKind, GitError};
pub use fuzzy::{fuzzy_filter, fuzzy_score};
pub use i18n::{Language, language, set_language};
pub use process::CancelToken;
pub use repository::{
    ConflictSide, MAX_DIFF_BYTES, MergeResult, NETWORK_TIMEOUT, Operation, PUSH_TIMEOUT, Repository, SwitchResult,
    UntrackedFiles,
};
pub use runner::{GitOutput, GitRunner, RunOptions};
pub use shell::{load_shell_environment, persistable};
pub use status::{ChangeKind, ConflictKind, FileChange, HeadState, RepoStatus};
pub use watcher::{Changes, RepoWatcher};
pub use weburl::{HostingService, pull_request_url};
