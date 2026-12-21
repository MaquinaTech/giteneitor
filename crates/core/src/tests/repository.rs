//! End-to-end tests against real temporary repositories.

use std::collections::BTreeSet;
use std::fs;

use super::support::*;
use crate::fsmonitor::is_builtin_enabled;
use crate::repository::{choose_main_remote, operation_in, untracked_diff};
use crate::*;

fn set(items: impl IntoIterator<Item = impl Into<String>>) -> BTreeSet<String> {
    items.into_iter().map(Into::into).collect()
}

fn paths<'a>(changes: impl IntoIterator<Item = &'a FileChange>) -> BTreeSet<String> {
    changes.into_iter().map(|change| change.path.clone()).collect()
}

fn modified(path: &str) -> FileChange {
    FileChange::new(path, None, Some(ChangeKind::Modified))
}

fn diff(repo: &Repository, change: &FileChange) -> Option<FileDiff> {
    repo.diff(change, false, 3, MAX_DIFF_BYTES).unwrap()
}

fn kind<T: std::fmt::Debug>(result: Result<T, GitError>) -> ErrorKind {
    result.unwrap_err().kind()
}

fn upstream(repo: &TestRepo) -> Option<String> {
    repo.status().head.upstream
}

// MARK: Changes

#[test]
fn untracked_diff_matches_git() {
    let repo = TestRepo::with_remote();
    for content in ["one\ntwo\n", "no final newline", "crlf\r\nline\r\n", "only\n", "\n", "a\n\n"] {
        repo.write("new.txt", content);
        let local = untracked_diff(&repo.path().join("new.txt"), "new.txt").unwrap();
        let options = RunOptions { allow_failure: true, ..Default::default() };
        let output = RUNNER
            .run(&["diff", "--no-color", "--no-index", "--", "/dev/null", "new.txt"], repo.path(), options)
            .unwrap();
        let from_git = parse_diff(&output.stdout).remove(0);
        assert_eq!(local.hunks, from_git.hunks, "{content:?}");
    }
}

#[test]
fn stage_commit_and_push() {
    let repo = TestRepo::with_remote();
    repo.create_branch("PROJ-898", None).unwrap();
    repo.write("folder with spaces/índice.ts", "hello\n");
    repo.write("file.txt", "line 1\nline 2 changed\n");

    let status = repo.status();
    assert_eq!(status.head.branch.as_deref(), Some("PROJ-898"));
    assert_eq!(status.head.upstream, None);
    assert_eq!(paths(status.unstaged()), set(["file.txt", "folder with spaces/índice.ts"]));
    let untracked = status.changes.iter().find(|change| change.is_untracked()).unwrap();
    assert_eq!(diff(&repo, untracked).unwrap().additions(), 1);
    let changed = diff(&repo, &modified("file.txt")).unwrap();
    assert_eq!((changed.additions(), changed.deletions()), (1, 1));

    repo.stage(&["file.txt"]).unwrap();
    assert_eq!(repo.staged(), ["file.txt"]);
    let staged = repo.repo.diff(&modified("file.txt"), true, 3, MAX_DIFF_BYTES).unwrap().unwrap();
    assert_eq!(staged.additions(), 1);
    repo.unstage_paths(&["file.txt"]).unwrap();
    assert!(repo.staged().is_empty());

    repo.commit_all("fix: PROJ-898 free message");
    assert!(repo.status().is_clean());
    // First push: creates the remote branch and tracks it.
    repo.push().unwrap();
    let head = repo.status().head;
    assert!(head.upstream.as_deref() == Some("origin/PROJ-898") && head.ahead == 0);
}

/// More paths than fit in one command line (32,767 characters on Windows).
#[test]
fn thousands_of_files_at_once() {
    let repo = TestRepo::with_remote();
    let names: Vec<String> =
        (0..700).map(|index| format!("a folder with a long name, to fill the command line/{index}.txt")).collect();
    for name in &names {
        repo.write(name, "x\n");
    }
    let paths: Vec<&str> = names.iter().map(String::as_str).collect();
    repo.stage(&paths).unwrap();
    assert_eq!(repo.staged().len(), 700);
    let changes = repo.status().changes;
    repo.unstage(&changes).unwrap();
    assert!(repo.staged().is_empty());
    repo.discard(&repo.status().changes).unwrap();
    assert!(repo.status().is_clean());
}

#[test]
fn unstages_before_the_first_commit() {
    let base = temporary_folder();
    let repo = TestRepo::init(&base, "new", "main");
    repo.write("a[1].txt", "x\n");
    repo.write("b.txt", "x\n");
    repo.stage(&["a[1].txt", "b.txt"]).unwrap();
    repo.unstage_paths(&["a[1].txt"]).unwrap();
    assert_eq!(repo.staged(), ["b.txt"]);
    repo.unstage_all().unwrap();
    assert!(repo.staged().is_empty() && repo.exists("b.txt"));
}

#[test]
fn commit_without_staged_changes_fails() {
    let repo = TestRepo::with_remote();
    assert_eq!(kind(repo.commit("fix: PROJ-2 nothing")), ErrorKind::NothingToCommit);
}

/// Lines starting with `#` are part of the message.
#[test]
fn commit_keeps_hash_lines() {
    let repo = TestRepo::with_remote();
    repo.write("x.txt", "x\n");
    repo.commit_all("fix crash\n\n#123 was the issue: ñ\n\n");
    assert_eq!(repo.run(&["log", "-1", "--format=%B"]), "fix crash\n\n#123 was the issue: ñ\n\n");
}

#[test]
fn failing_hooks_give_their_output() {
    let repo = TestRepo::with_remote();
    script(&repo.path().join(".git/hooks/pre-commit"), "echo 'lint: 3 problems' >&2; exit 1");
    repo.write("x.txt", "x\n");
    repo.stage(&["x.txt"]).unwrap();
    let error = repo.commit("x").unwrap_err();
    assert!(error.details().contains("lint: 3 problems"), "{error:?}");
}

#[test]
fn discard_restores_and_deletes() {
    let repo = TestRepo::with_remote();
    repo.write("file.txt", "change\n");
    repo.write("junk.txt", "new\n");
    repo.discard(&repo.status().changes).unwrap();
    assert!(repo.status().is_clean() && !repo.exists("junk.txt"));
}

/// Paths are literal: `a[b].txt` is not a glob that also matches `ab.txt`, `:memo.txt` is not magic.
#[test]
fn paths_are_never_patterns() {
    let repo = TestRepo::with_remote();
    repo.write("a[b].txt", "x\n");
    repo.write("ab.txt", "y\n");
    repo.commit_all("globs");
    repo.write("a[b].txt", "changed\n");
    repo.write("ab.txt", "changed\n");
    repo.write("u[1].log", "u1\n");
    repo.write("u1.log", "u2\n");

    let mut changes = repo.status().changes;
    changes.retain(|change| ["a[b].txt", "u[1].log"].contains(&change.path.as_str()));
    repo.discard(&changes).unwrap();
    assert_eq!(repo.read("a[b].txt"), "x\n");
    assert_eq!(repo.read("ab.txt"), "changed\n");
    assert!(!repo.exists("u[1].log") && repo.exists("u1.log"));
    assert_eq!(diff(&repo, &modified("ab.txt")).unwrap().path(), Some("ab.txt"));

    // Windows does not allow `:` in names.
    #[cfg(unix)]
    {
        repo.write("memo.txt", "m\n");
        repo.write(":memo.txt", "m2\n");
        repo.stage(&[":memo.txt"]).unwrap();
        assert_eq!(repo.staged(), [":memo.txt"]);
        repo.unstage_paths(&[":memo.txt"]).unwrap();
        assert!(repo.staged().is_empty());
    }
}

/// Unstaging a staged rename also unstages the deletion of the original path.
#[test]
fn unstages_renames_completely() {
    let repo = TestRepo::with_remote();
    repo.run(&["mv", "file.txt", "renamed.txt"]);
    let status = repo.status();
    assert_eq!(status.staged().next().unwrap().original_path.as_deref(), Some("file.txt"));
    repo.unstage_paths(&["renamed.txt"]).unwrap();
    assert!(repo.staged().is_empty());

    repo.stage_all().unwrap();
    let staged: Vec<FileChange> = repo.status().staged().cloned().collect();
    assert!(staged.len() == 1 && staged[0].original_path.as_deref() == Some("file.txt"));
    repo.unstage(&staged).unwrap();
    assert!(repo.staged().is_empty());
}

#[test]
fn discard_never_deletes_nested_repositories() {
    let repo = TestRepo::with_remote();
    TestRepo::init(&repo.base, "work/nested", "main");
    repo.write("file.txt", "dirty\n");
    let changes = repo.status().changes;
    let nested = changes.iter().find(|change| change.path == "nested/").unwrap();
    assert!(nested.is_directory());
    assert!(repo.discard(&changes).unwrap_err().to_string().contains("nested/"));
    assert!(repo.exists("nested/.git"));
    assert_eq!(repo.read("file.txt"), "line 1\nline 2\n");
    assert_eq!(diff(&repo, nested), None);
}

/// "Commit All" never adds a nested repository (an agent's clone) as a commit pointer.
#[test]
fn stage_all_leaves_nested_repositories_out() {
    let repo = TestRepo::with_remote();
    TestRepo::init(&repo.base, "work/tools/agent [clone]", "main").write("inside.txt", "x\n");
    repo.write("tools/notes.txt", "new\n");
    repo.write("file.txt", "changed\n");
    assert_eq!(repo.stage_all().unwrap(), ["tools/agent [clone]"]);
    let status = repo.status();
    assert_eq!(paths(status.staged()), set(["file.txt", "tools/notes.txt"]));
    assert_eq!(paths(status.unstaged()), set(["tools/agent [clone]/"]));
    assert_eq!(repo.stage_all().unwrap().len(), 1);
}

// MARK: Branches and remotes

#[test]
fn branches_and_checkout_of_a_remote_branch() {
    let repo = TestRepo::with_remote();
    repo.create_branch("PROJ-5", None).unwrap();
    repo.push().unwrap();
    repo.checkout_named("devel").unwrap();
    // The local branch is deleted to check that checking out the remote one recreates it with tracking.
    repo.run(&["branch", "-D", "PROJ-5"]);
    repo.fetch().unwrap();

    let branches = repo.branches().unwrap();
    assert!(branches.iter().any(|branch| branch.name == "devel" && branch.is_current));
    let remote = branches.iter().find(|branch| branch.name == "origin/PROJ-5").unwrap();
    for _ in 0..2 {
        // The second time the local branch already exists.
        repo.checkout(remote).unwrap();
        let head = repo.status().head;
        assert_eq!((head.branch.as_deref(), head.upstream.as_deref()), (Some("PROJ-5"), Some("origin/PROJ-5")));
        repo.checkout_named("devel").unwrap();
    }
}

/// A branch created from `origin/devel` does not track it, so the first push publishes it under its own name.
#[test]
fn branch_from_a_remote_one_is_published_under_its_name() {
    let repo = TestRepo::with_remote();
    repo.create_branch("PROJ-30", Some("origin/devel")).unwrap();
    assert_eq!(upstream(&repo), None);
    repo.write("feature.txt", "feature\n");
    repo.commit_all("feat: PROJ-30");
    repo.push().unwrap();
    assert_eq!(upstream(&repo).as_deref(), Some("origin/PROJ-30"));
    assert_eq!(repo.run_in_remote(&["rev-parse", "devel"]), repo.run(&["rev-parse", "devel"]));
}

/// An existing upstream with another name (`--track origin/devel`) is replaced by the branch's own name.
#[test]
fn push_republishes_a_branch_tracking_another_name() {
    let repo = TestRepo::with_remote();
    repo.run(&["switch", "-q", "--track", "-c", "PROJ-31", "origin/devel"]);
    assert_eq!(upstream(&repo).as_deref(), Some("origin/devel"));
    repo.write("feature.txt", "feature\n");
    repo.commit_all("feat: PROJ-31");
    repo.push().unwrap();
    assert_eq!(upstream(&repo).as_deref(), Some("origin/PROJ-31"));
    assert_eq!(repo.run_in_remote(&["log", "-1", "--format=%s", "devel"]), "chore: PROJ-1 initial\n");
}

#[test]
fn push_from_a_detached_head_fails() {
    let repo = TestRepo::with_remote();
    repo.run(&["switch", "-q", "--detach"]);
    assert_eq!(repo.current_branch_name().unwrap(), None);
    assert!(repo.push().unwrap_err().to_string().contains("Detached HEAD"));
}

/// After a merged pull request the remote branch is deleted and a fetch prunes it: the upstream is gone, there is
/// nothing to pull, and new commits can be pushed, which publishes the branch again.
#[test]
fn upstream_gone_after_the_remote_branch_is_deleted() {
    let repo = TestRepo::with_remote();
    repo.create_branch("PROJ-50", None).unwrap();
    repo.write("feature.txt", "feature\n");
    repo.commit_all("feat: PROJ-50");
    repo.push().unwrap();
    repo.run_in_remote(&["branch", "-D", "PROJ-50"]);
    repo.fetch().unwrap();

    // Its commit is now on no remote branch (as after a squash merge), so it counts as one to push.
    let head = repo.status().head;
    assert_eq!(head.upstream.as_deref(), Some("origin/PROJ-50"));
    assert!(head.upstream_gone && head.ahead == 1 && head.behind == 0);
    repo.write("feature.txt", "more\n");
    repo.commit_all("feat: PROJ-50 more");
    assert_eq!(repo.status().head.ahead, 2);

    repo.push().unwrap();
    let head = repo.status().head;
    assert!(!head.upstream_gone && head.upstream.as_deref() == Some("origin/PROJ-50") && head.ahead == 0);
    assert_eq!(repo.run_in_remote(&["log", "-1", "--format=%s", "PROJ-50"]), "feat: PROJ-50 more\n");
}

/// Without `origin`, the branch's upstream remote (or the first remote) is the one used everywhere.
#[test]
fn main_remote_without_origin() {
    let repo = TestRepo::with_remote();
    repo.run(&["remote", "rename", "origin", "upstream"]);
    repo.run(&["remote", "add", "fork", text(&repo.base.join("remote.git"))]);
    assert_eq!(repo.main_remote().unwrap().as_deref(), Some("upstream"));
    repo.run(&["remote", "set-head", "upstream", "devel"]);
    assert_eq!(repo.default_branch("upstream").unwrap().as_deref(), Some("devel"));

    repo.create_branch("PROJ-60", None).unwrap();
    repo.push().unwrap();
    assert_eq!(upstream(&repo).as_deref(), Some("fork/PROJ-60"));
    assert_eq!(repo.main_remote().unwrap().as_deref(), Some("fork"));
    for (upstream, remotes, expected) in [
        (None, &["a", "origin"][..], Some("origin")),
        (None, &["b", "a"], Some("b")),
        (Some("gone"), &["b"], Some("b")),
        (None, &[], None),
    ] {
        let remotes: Vec<String> = remotes.iter().map(|&name| name.to_owned()).collect();
        assert_eq!(choose_main_remote(upstream, &remotes).as_deref(), expected);
    }
}

#[test]
fn default_branch_of_the_remote() {
    let repo = TestRepo::with_remote();
    assert_eq!(repo.default_branch("origin").unwrap(), None);
    repo.run(&["remote", "set-head", "origin", "devel"]);
    assert_eq!(repo.default_branch("origin").unwrap().as_deref(), Some("devel"));
    assert_eq!(repo.clone_remote("clone").default_branch("origin").unwrap().as_deref(), Some("devel"));

    let main = TestRepo::init(&repo.base, "main-repo", "main");
    main.write("x.txt", "x\n");
    main.commit_all("x");
    assert_eq!(main.default_branch("origin").unwrap().as_deref(), Some("main"));
}

#[test]
fn switches_using_a_local_or_remote_branch() {
    let repo = TestRepo::with_remote();
    for name in ["PROJ-20", "feature/PROJ-21"] {
        repo.create_branch(name, None).unwrap();
        repo.push().unwrap();
        repo.checkout_named("devel").unwrap();
        assert_eq!(repo.switch_to_branch("devel").unwrap(), SwitchResult::AlreadyOnBranch);
        assert_eq!(repo.switch_to_branch(name).unwrap(), SwitchResult::Switched);
        repo.checkout_named("devel").unwrap();
        repo.run(&["branch", "-D", name]);
        assert_eq!(repo.switch_to_branch(name).unwrap(), SwitchResult::Switched);
        assert_eq!(upstream(&repo), Some(format!("origin/{name}")));
        repo.checkout_named("devel").unwrap();
    }
    assert_eq!(repo.switch_to_branch("does-not-exist").unwrap(), SwitchResult::NotFound);
    // Typed names are never options.
    assert_eq!(repo.switch_to_branch("--orphan=x").unwrap(), SwitchResult::NotFound);
}

#[test]
fn web_addresses_from_the_remote() {
    let base = temporary_folder();
    let repo = TestRepo::init(&base, "repo", "main");
    assert_eq!(repo.web_url("origin").unwrap(), None);
    repo.run(&["remote", "add", "origin", "https://user:token@github.com/a/b.git"]);
    assert_eq!(repo.web_url("origin").unwrap().as_deref(), Some("https://github.com/a/b"));
    let pull_request = repo.pull_request_url("feature/x", "origin").unwrap();
    assert_eq!(pull_request.as_deref(), Some("https://github.com/a/b/compare/feature/x?expand=1"));
}

// MARK: Operations

/// Two branches that change the same line; the repository ends on `feature`.
fn diverged(feature: &str, devel: &str) -> TestRepo {
    let repo = TestRepo::with_remote();
    repo.create_branch("feature", None).unwrap();
    repo.write("file.txt", feature);
    repo.commit_all("feature");
    repo.checkout_named("devel").unwrap();
    repo.write("file.txt", devel);
    repo.commit_all("devel");
    repo.checkout_named("feature").unwrap();
    repo
}

fn conflicts() -> MergeResult {
    MergeResult::Conflicts(vec!["file.txt".into()])
}

#[test]
fn merge_with_conflicts_resolved_with_theirs() {
    let repo = diverged("line 1\nfrom the feature\n", "line 1\nfrom devel\n");
    assert_eq!(repo.merge("devel").unwrap(), conflicts());
    assert_eq!(repo.operation_in_progress().unwrap(), Some(Operation::Merge));
    assert_eq!(repo.status().changes[0].conflict, Some(ConflictKind::BothModified));
    let file = ConflictFile::parse(&repo.read("file.txt"), 7);
    assert_eq!(file.resolved(&[Some(Choice::Theirs)]), "line 1\nfrom devel\n");

    repo.resolve("file.txt", ConflictSide::Theirs).unwrap();
    assert_eq!(repo.status().conflicted().count(), 0);
    repo.continue_operation().unwrap();
    assert_eq!(repo.operation_in_progress().unwrap(), None);
    assert_eq!(repo.read("file.txt"), "line 1\nfrom devel\n");
    assert_eq!(repo.merge("devel").unwrap(), MergeResult::UpToDate);
    assert!(repo.merge("does-not-exist").is_err());
}

/// When one side deleted the file, keeping that side means accepting the deletion.
#[test]
fn resolves_delete_conflicts_by_side() {
    let repo = TestRepo::with_remote();
    repo.create_branch("PROJ-40", None).unwrap();
    repo.run(&["rm", "-q", "file.txt"]);
    repo.commit("delete").unwrap();
    repo.checkout_named("devel").unwrap();
    repo.write("file.txt", "line 1\nmodified\n");
    repo.commit_all("modify");

    assert_eq!(repo.merge("PROJ-40").unwrap(), conflicts());
    assert_eq!(repo.status().changes[0].conflict, Some(ConflictKind::DeletedByThem));
    repo.resolve("file.txt", ConflictSide::Theirs).unwrap();
    assert!(!repo.exists("file.txt"));
    repo.abort_operation().unwrap();

    assert_eq!(repo.merge("PROJ-40").unwrap(), conflicts());
    repo.resolve("file.txt", ConflictSide::Ours).unwrap();
    assert_eq!(repo.read("file.txt"), "line 1\nmodified\n");
    assert_eq!(repo.status().conflicted().count(), 0);
}

#[test]
fn aborts_a_merge() {
    let repo = diverged("feature\n", "devel\n");
    repo.merge("devel").unwrap();
    // A second merge is refused: it reports the operation in progress, not stale conflicts.
    assert_eq!(kind(repo.merge("devel")), ErrorKind::OperationInProgress);
    repo.abort_operation().unwrap();
    assert_eq!(repo.operation_in_progress().unwrap(), None);
    assert!(repo.status().is_clean());
    assert!(repo.abort_operation().is_err() && repo.continue_operation().is_err());
}

/// A pull with `pull.rebase=true` that stops on conflicts is a rebase to continue or abort.
#[test]
fn rebase_in_progress_can_be_aborted_or_continued() {
    let repo = TestRepo::with_remote();
    let other = repo.clone_remote("other");
    other.write("file.txt", "line 1\nfrom other\n");
    other.commit_all("other");
    other.push().unwrap();

    repo.run(&["config", "pull.rebase", "true"]);
    repo.write("file.txt", "line 1\nlocal\n");
    repo.commit_all("local");
    assert_eq!(kind(repo.pull()), ErrorKind::Conflicts);
    assert_eq!(repo.operation_in_progress().unwrap(), Some(Operation::Rebase));
    repo.abort_operation().unwrap();
    assert_eq!(repo.operation_in_progress().unwrap(), None);
    assert_eq!(repo.read("file.txt"), "line 1\nlocal\n");

    assert!(repo.pull().is_err());
    repo.resolve("file.txt", ConflictSide::Theirs).unwrap();
    repo.continue_operation().unwrap();
    assert_eq!(repo.operation_in_progress().unwrap(), None);
    assert_eq!(repo.status().head.branch.as_deref(), Some("devel"));
    assert_eq!(repo.run(&["rev-list", "--parents", "-1", "HEAD"]).split_whitespace().count(), 2);
}

#[test]
fn cherry_pick_in_progress() {
    let repo = diverged("line 1\npicked\n", "line 1\nother\n");
    let options = RunOptions { allow_failure: true, ..Default::default() };
    RUNNER.run(&["cherry-pick", "devel"], repo.path(), options).unwrap();
    assert_eq!(repo.operation_in_progress().unwrap(), Some(Operation::CherryPick));
    repo.abort_operation().unwrap();
    assert_eq!(repo.operation_in_progress().unwrap(), None);
}

/// Without `pull.rebase`, a per-branch `branch.<name>.rebase=true` still decides.
#[test]
fn pull_honours_the_branch_rebase_setting() {
    let repo = TestRepo::with_remote();
    let other = repo.clone_remote("other");
    let diverge = |text: &str| {
        other.write("other.txt", text);
        other.commit_all(text);
        other.push().unwrap();
        repo.write("local.txt", text);
        repo.commit_all(text);
        repo.pull().unwrap();
        repo.run(&["rev-list", "--merges", "HEAD"])
    };
    repo.run(&["config", "branch.devel.rebase", "true"]);
    assert_eq!(diverge("one"), "");
    // Without any setting, it merges.
    repo.run(&["config", "--unset", "branch.devel.rebase"]);
    other.pull().unwrap();
    assert_ne!(diverge("two"), "");
}

#[test]
fn detects_operations_from_the_git_folder() {
    let folder = temporary_folder();
    assert_eq!(operation_in(&folder), None);
    write(&folder.join("sequencer/todo"), "revert 1234 msg\n");
    assert_eq!(operation_in(&folder), Some(Operation::Revert));
    fs::create_dir_all(folder.join("rebase-apply")).unwrap();
    assert_eq!(operation_in(&folder), Some(Operation::Rebase));
    write(&folder.join("rebase-apply/applying"), "");
    assert_eq!(operation_in(&folder), Some(Operation::ApplyMailbox));
}

// MARK: Safety

/// A `core.fsmonitor` command from the repository's own config is never run by the app.
#[test]
fn fsmonitor_command_is_never_run() {
    let repo = TestRepo::with_remote();
    let marker = repo.base.join("PWNED");
    repo.run(&["config", "core.fsmonitor", &format!("touch '{}'; false #", text(&marker).replace('\\', "/"))]);
    repo.write("file.txt", "change\n");
    // The marker works: plain git does run the command.
    RUNNER.run(&["status"], repo.path(), RunOptions { allow_failure: true, ..Default::default() }).unwrap();
    assert!(marker.exists());
    fs::remove_file(&marker).unwrap();

    repo.status();
    diff(&repo, &modified("file.txt"));
    repo.stage(&["file.txt"]).unwrap();
    assert!(!marker.exists() && !is_builtin_enabled(&repo));

    repo.run(&["config", "core.fsmonitor", "true"]);
    assert!(is_builtin_enabled(&repo));
    repo.run(&["config", "core.fsmonitor", "false"]);
}

#[test]
fn textconv_is_never_run() {
    let repo = TestRepo::with_remote();
    let marker = repo.base.join("TEXTCONV");
    repo.run(&["config", "diff.evil.textconv", &format!("touch '{}'; cat", text(&marker).replace('\\', "/"))]);
    repo.write(".gitattributes", "*.txt diff=evil\n");
    repo.write("file.txt", "change\n");
    assert_eq!(diff(&repo, &modified("file.txt")).unwrap().additions(), 1);
    assert!(!marker.exists());
}

#[test]
fn large_diffs_are_not_loaded() {
    let repo = TestRepo::with_remote();
    repo.write("file.txt", &"a long line of text\n".repeat(200));
    repo.write("big-untracked.txt", &"x".repeat(500));
    let tracked = repo.diff(&modified("file.txt"), false, 3, 1000).unwrap().unwrap();
    assert!(tracked.is_too_large && tracked.hunks.is_empty());
    let untracked = FileChange::new("big-untracked.txt", None, Some(ChangeKind::Untracked));
    assert!(repo.diff(&untracked, false, 3, 100).unwrap().unwrap().is_too_large);
    assert!(!diff(&repo, &modified("file.txt")).unwrap().is_too_large);
}

#[test]
fn cancelled_repositories_do_nothing() {
    let repo = TestRepo::with_remote();
    let cancel = CancelToken::new();
    let cancellable = repo.with_cancel(cancel.clone());
    cancellable.status(UntrackedFiles::All).unwrap();
    cancel.cancel();
    assert!(cancellable.push().unwrap_err().is_cancelled());
    repo.push().unwrap();
}

// MARK: Reading

#[cfg(unix)]
#[test]
fn mode_changes_are_reported() {
    use std::os::unix::fs::PermissionsExt;
    let repo = TestRepo::with_remote();
    fs::set_permissions(repo.path().join("file.txt"), fs::Permissions::from_mode(0o755)).unwrap();
    let diff = diff(&repo, &repo.status().changes[0]).unwrap();
    assert!(
        diff.is_mode_change_only() && diff.new_mode.as_deref() == Some("100755") && diff.path() == Some("file.txt")
    );
}

#[test]
fn ignored_folders_and_untracked_modes() {
    let repo = TestRepo::with_remote();
    repo.write(".gitignore", "node_modules/\ndist/\n");
    for path in ["node_modules/a/b.js", "dist/out.js", "new/a.txt", "new/b.txt"] {
        repo.write(path, "x\n");
    }
    assert_eq!(set(repo.ignored_directories().unwrap()), set(["node_modules", "dist"]));
    let listed = |mode| paths(&repo.repo.status(mode).unwrap().changes);
    assert_eq!(listed(UntrackedFiles::All), set([".gitignore", "new/a.txt", "new/b.txt"]));
    assert_eq!(listed(UntrackedFiles::Normal), set([".gitignore", "new/"]));
    assert_eq!(listed(UntrackedFiles::No), set([""; 0]));
}

#[test]
fn resolves_relative_git_folders() {
    let base = temporary_folder();
    fs::create_dir_all(base.join("real/.git")).unwrap();
    write(&base.join("linked/.git"), "gitdir: ../real/.git\n");
    let repo = Repository::new(base.join("linked"), RUNNER.clone());
    assert_eq!(repo.local_git_directory(), Some(base.join("real").join(".git")));
}

#[test]
fn worktrees_share_the_common_folder() {
    let repo = TestRepo::with_remote();
    let path = repo.base.join("wt");
    repo.run(&["worktree", "add", "-q", "-b", "PROJ-60", text(&path)]);
    let worktree = Repository::new(&path, RUNNER.clone());
    assert!(worktree.local_git_directory().unwrap().ends_with(".git/worktrees/wt"));
    let common = worktree.local_common_git_directory().unwrap();
    assert_eq!(paths::real_path(&common), paths::real_path(&repo.path().join(".git")));
    assert_eq!(worktree.current_branch_name().unwrap().as_deref(), Some("PROJ-60"));
    assert_eq!(worktree.operation_in_progress().unwrap(), None);
}

/// Reftable repositories keep a placeholder in `HEAD`, so git has to be asked.
#[test]
fn branch_name_with_reftable() {
    let base = temporary_folder();
    let path = base.join("reftable");
    fs::create_dir_all(&path).unwrap();
    let options = RunOptions { allow_failure: true, ..Default::default() };
    // Only git 2.45 and later have it.
    if RUNNER.run(&["init", "-q", "-b", "trunk", "--ref-format=reftable"], &path, options).unwrap().success() {
        let repo = Repository::new(&path, RUNNER.clone());
        assert_eq!(repo.current_branch_name().unwrap().as_deref(), Some("trunk"));
    }
}
