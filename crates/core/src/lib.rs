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
mod fuzzy;
mod i18n;
mod patch;
mod paths;
mod policy;
mod process;
mod program;
mod repository;
mod review;
mod runner;
mod shell;
mod snapshot;
mod ssh;
mod status;
mod watcher;
mod weburl;
mod worktree;

#[cfg(test)]
mod tests;

pub use branch::Branch;
pub use conflict::{Choice, ConflictBlock, ConflictFile, Segment, has_conflict_markers};
pub use diff::{DiffHunk, DiffLine, FileDiff, LineKind, parse_diff};
pub use discovery::{DiscoveredRepo, scan, scan_roots};
pub use environment::Environment;
pub use error::{ErrorKind, GitError};
pub use fuzzy::{fuzzy_filter, fuzzy_score};
pub use i18n::{Language, language, set_language};
pub use patch::HunkAction;
pub use process::CancelToken;
pub use program::{find_program, run_program};
pub use repository::{
    ConflictSide, MAX_DIFF_BYTES, MergeResult, NETWORK_TIMEOUT, Operation, PUSH_TIMEOUT, Repository, SwitchResult,
    UntrackedFiles,
};
pub use review::{Review, ReviewFile, Reviewed};
pub use runner::{GitOutput, GitRunner, RunOptions};
pub use shell::{load_shell_environment, persistable};
pub use snapshot::{RestorePoint, RestoreReason, Restored, Version};
pub use status::{ChangeKind, ConflictKind, FileChange, HeadState, RepoStatus};
pub use watcher::{Changes, FolderWatcher, RepoWatcher};
pub use weburl::{HostingService, pull_request_url};
pub use worktree::{linked_worktrees, worktree_lock};
