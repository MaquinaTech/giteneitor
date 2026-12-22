//! Reviews, restore points, blocks of a diff and worktrees.

use std::fs;

use super::support::{TestRepo, text, write};
use crate::review::parse_raw;
use crate::{
    ChangeKind, FileChange, HunkAction, MAX_DIFF_BYTES, RestoreReason, Reviewed, UntrackedFiles, linked_worktrees,
    scan_roots, worktree_lock,
};

const TEN: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n";

fn branch_with_work() -> TestRepo {
    let repo = TestRepo::with_remote();
    repo.write("old name.txt", TEN);
    repo.write("gone.txt", "bye\n");
    repo.commit_all("more");
    repo.push().unwrap();
    repo.create_branch("feature/x", None).unwrap();
    repo.write("file.txt", "line 1\ncommitted\n");
    repo.run(&["mv", "old name.txt", "new [name].txt"]);
    fs::remove_file(repo.path().join("gone.txt")).unwrap();
    repo.commit_all("work");
    repo.write("ñ/new.txt", "new\n");
    repo
}

fn reviewed(repo: &TestRepo) -> Vec<(String, Reviewed)> {
    let review = repo.review("origin/devel").unwrap().unwrap();
    review.files.into_iter().map(|file| (file.change.path, file.reviewed)).collect()
}

fn added(diff: Option<crate::FileDiff>) -> Vec<String> {
    let lines = diff.unwrap().hunks.into_iter().flat_map(|hunk| hunk.lines);
    lines.filter(|line| line.kind == crate::LineKind::Added).map(|line| line.text).collect()
}

#[test]
fn a_review_has_what_is_committed_and_what_is_not() {
    let repo = branch_with_work();
    let review = repo.review("origin/devel").unwrap().unwrap();
    assert_eq!(review.commits, 1);
    let kinds: Vec<_> = review.files.iter().map(|file| (file.change.path.as_str(), file.change.unstaged)).collect();
    assert_eq!(
        kinds,
        [
            ("file.txt", Some(ChangeKind::Modified)),
            ("gone.txt", Some(ChangeKind::Deleted)),
            ("new [name].txt", Some(ChangeKind::Renamed)),
            ("ñ/new.txt", Some(ChangeKind::Untracked)),
        ]
    );
    // The diff goes on to what is on the disk.
    repo.write("file.txt", "line 1\ncommitted\nand not\n");
    let (diff, _) = repo.review_diff(&review.base, &review.files[0].change, false, MAX_DIFF_BYTES).unwrap();
    assert_eq!(added(diff), ["committed", "and not"]);
    assert_eq!(repo.review("no/such/branch").unwrap(), None);
}

#[test]
fn a_reviewed_file_shows_only_what_changed_since() {
    let repo = branch_with_work();
    let review = repo.review("origin/devel").unwrap().unwrap();
    let paths: Vec<&str> = review.files.iter().map(|file| file.change.path.as_str()).collect();
    assert!(repo.mark_reviewed(&paths, None).unwrap());
    assert!(reviewed(&repo).iter().all(|(_, state)| *state == Reviewed::Yes));
    // The user's index and history are as they were.
    assert_eq!(repo.run(&["status", "--short"]), "?? ñ/\n");
    assert_eq!(repo.run(&["log", "--all", "--format=%s"]).lines().count(), 3);

    // A commit does not change the files: they are still reviewed.
    repo.commit_all("the rest");
    assert!(reviewed(&repo).iter().all(|(_, state)| *state == Reviewed::Yes));

    repo.write("file.txt", "line 1\ncommitted\nlater\n");
    repo.write("gone.txt", "back\n");
    let states = reviewed(&repo);
    assert_eq!(states[0], ("file.txt".to_owned(), Reviewed::Changed));
    assert_eq!(states[1], ("gone.txt".to_owned(), Reviewed::Changed));
    assert_eq!(states[2].1, Reviewed::Yes);
    let since = |path: &str| {
        let change = FileChange::new(path, None, Some(ChangeKind::Modified));
        repo.review_diff(&review.base, &change, true, MAX_DIFF_BYTES).unwrap()
    };
    assert_eq!(added(since("file.txt").0), ["later"]);
    assert_eq!(added(since("gone.txt").0), ["back"]);

    // What the user was looking at is not what there is now.
    let (_, seen) = since("file.txt");
    repo.write("file.txt", "something else\n");
    assert!(!repo.mark_reviewed(&["file.txt"], Some(("file.txt", &seen))).unwrap());
    assert_eq!(reviewed(&repo)[0].1, Reviewed::Changed);
    repo.unmark_reviewed(&["file.txt"]).unwrap();
    assert_eq!(reviewed(&repo)[0].1, Reviewed::No);

    // Other branches have their own marks, which go away with them.
    repo.run(&["stash", "-q"]);
    repo.create_branch("other", None).unwrap();
    assert!(reviewed(&repo).iter().all(|(_, state)| *state == Reviewed::No));
    repo.run(&["branch", "-D", "feature/x"]);
    repo.run(&["branch", "-m", "feature"]);
    repo.mark_reviewed(&["file.txt"], None).unwrap();
    assert_eq!(
        repo.run(&["for-each-ref", "--format=%(refname)", "refs/giteneitor"]),
        "refs/giteneitor/review/feature\n"
    );
}

#[test]
fn what_is_discarded_can_be_restored() {
    let repo = branch_with_work();
    repo.write("file.txt", "precious\r\n");
    repo.write("a/b/new.txt", "also\n");
    fs::remove_file(repo.path().join("new [name].txt")).unwrap();
    let changes = repo.status().changes;
    let point = repo.discard_saving(&changes).unwrap().unwrap();
    assert_eq!((point.files, point.reason), (4, RestoreReason::Discard));
    assert_eq!(point.branch.as_deref(), Some("feature/x"));
    assert!(repo.status().is_clean());
    assert_eq!(repo.restore_points().unwrap(), std::slice::from_ref(&point));

    // What there is now is saved too, and what is not in the restore point stays.
    repo.write("file.txt", "newer\n");
    repo.write("other.txt", "other\n");
    let restored = repo.restore(&point).unwrap();
    assert_eq!((restored.files, restored.skipped.len()), (4, 0));
    assert_eq!(repo.read("file.txt"), "precious\r\n");
    assert_eq!((repo.read("a/b/new.txt"), repo.read("ñ/new.txt")), ("also\n".into(), "new\n".into()));
    assert!(!repo.exists("new [name].txt") && repo.exists("other.txt"));
    repo.restore(&restored.before.unwrap()).unwrap();
    assert_eq!(repo.read("file.txt"), "newer\n");
    assert!(repo.exists("new [name].txt") && !repo.exists("a/b/new.txt"));

    // A folder in the place of a file is not deleted.
    fs::remove_file(repo.path().join("file.txt")).unwrap();
    repo.write("file.txt/inside.txt", "keep\n");
    assert_eq!(repo.restore(&point).unwrap().skipped, ["file.txt"]);
    assert_eq!(repo.read("file.txt/inside.txt"), "keep\n");
}

#[test]
fn only_the_last_restore_points_are_kept() {
    let repo = TestRepo::with_remote();
    for number in 0..crate::snapshot::MAX_RESTORE_POINTS + 3 {
        repo.write("file.txt", &format!("{number}\n"));
        repo.save_everything(RestoreReason::Manual).unwrap().unwrap();
    }
    let points = repo.restore_points().unwrap();
    assert_eq!(points.len(), crate::snapshot::MAX_RESTORE_POINTS);
    repo.restore(&points[1]).unwrap();
    assert_eq!(repo.read("file.txt"), format!("{}\n", crate::snapshot::MAX_RESTORE_POINTS + 1));
    // The oldest one is gone by now, and says so.
    assert!(repo.restore(points.last().unwrap()).is_err());
    repo.run(&["restore", "file.txt"]);
    assert_eq!(repo.save_everything(RestoreReason::Manual).unwrap(), None);
}

#[test]
fn a_link_is_saved_as_a_link() {
    if cfg!(windows) {
        return;
    }
    let repo = TestRepo::with_remote();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc", repo.path().join("link")).unwrap();
    let point = repo.discard_saving(&repo.status().changes).unwrap().unwrap();
    assert!(fs::symlink_metadata(repo.path().join("link")).is_err());
    repo.restore(&point).unwrap();
    assert_eq!(fs::read_link(repo.path().join("link")).unwrap().to_str(), Some("/etc"));
}

#[test]
fn an_aborted_merge_can_be_restored() {
    let repo = TestRepo::with_remote();
    repo.create_branch("other", None).unwrap();
    repo.write("file.txt", "theirs\n");
    repo.commit_all("theirs");
    repo.checkout_named("devel").unwrap();
    repo.write("file.txt", "ours\n");
    repo.commit_all("ours");
    repo.merge("other").unwrap();
    repo.write("file.txt", "half resolved\n");
    let point = repo.abort_saving().unwrap().unwrap();
    assert_eq!(repo.read("file.txt"), "ours\n");
    repo.restore(&point).unwrap();
    assert_eq!(repo.read("file.txt"), "half resolved\n");
}

#[test]
fn a_block_goes_alone() {
    let repo = TestRepo::with_remote();
    repo.write("ñ [1].txt", TEN);
    repo.commit_all("ten");
    let edited = TEN.replace("\n2\n", "\ntwo\n").replace("14\n", "fourteen\n");
    let edited = edited.strip_suffix('\n').unwrap();
    repo.write("ñ [1].txt", edited);
    #[cfg(unix)]
    fs::set_permissions(repo.path().join("ñ [1].txt"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let change = || repo.status().changes[0].clone();
    let diff = |staged| repo.diff(&change(), staged, 3, MAX_DIFF_BYTES).unwrap().unwrap();
    let before = diff(false);
    assert_eq!(before.hunks.len(), 2);

    repo.apply_hunk(&change(), HunkAction::Stage, 1, &before.hunks[1]).unwrap();
    assert_eq!(diff(true).hunks.len(), 1);
    // Only the content: the change of mode was not in that block.
    assert_eq!(diff(true).old_mode, None);
    assert_eq!(added(Some(diff(true))), ["fourteen", "15"]);
    assert_eq!(diff(false).hunks, before.hunks[..1]);
    // It is not the same block any more.
    assert!(repo.apply_hunk(&change(), HunkAction::Stage, 0, &before.hunks[1]).is_err());

    repo.apply_hunk(&change(), HunkAction::Unstage, 0, &diff(true).hunks[0]).unwrap();
    assert_eq!(repo.staged(), Vec::<String>::new());
    let point = repo.apply_hunk(&change(), HunkAction::Discard, 0, &before.hunks[0]).unwrap().unwrap();
    assert_eq!(repo.read("ñ [1].txt"), edited.replace("two\n", "2\n"));
    repo.restore(&point).unwrap();
    assert_eq!(repo.read("ñ [1].txt"), edited);
}

#[test]
fn a_block_with_windows_line_ends() {
    let repo = TestRepo::with_remote();
    repo.run(&["config", "core.autocrlf", "true"]);
    repo.write("dos.txt", &TEN.replace('\n', "\r\n"));
    repo.commit_all("dos");
    let edited = TEN.replace("\n2\n", "\ntwo\n").replace("14\n", "fourteen\n").replace('\n', "\r\n");
    repo.write("dos.txt", &edited);
    let change = repo.status().changes[0].clone();
    let diff = repo.diff(&change, false, 3, MAX_DIFF_BYTES).unwrap().unwrap();
    repo.apply_hunk(&change, HunkAction::Discard, 0, &diff.hunks[0]).unwrap();
    assert_eq!(repo.read("dos.txt"), edited.replace("two", "2"));
    let diff = repo.diff(&change, false, 3, MAX_DIFF_BYTES).unwrap().unwrap();
    repo.apply_hunk(&change, HunkAction::Stage, 0, &diff.hunks[0]).unwrap();
    assert!(repo.status().changes[0].unstaged.is_none());
}

#[test]
fn worktrees_are_found_where_agents_keep_them() {
    let repo = TestRepo::with_remote();
    let inside = repo.path().join(".claude/worktrees/fix");
    repo.add_worktree(&inside, "worktree-fix", None).unwrap();
    let elsewhere = repo.base.join("hidden/.codex/worktrees/1a2b/work");
    repo.add_worktree(&elsewhere, "codex/task", Some("origin/devel")).unwrap();
    let sibling = repo.base.join("beside");
    repo.create_branch("exists", None).unwrap();
    repo.checkout_named("devel").unwrap();
    let branches = repo.branches().unwrap();
    let branch = |name: &str| branches.iter().find(|branch| branch.name == name).unwrap().clone();
    repo.add_worktree_for(&sibling, &branch("exists")).unwrap();
    assert_eq!(linked_worktrees(repo.path()).len(), 3);
    // It never tracks what it starts from: its first push would go there.
    assert_eq!(repo.run(&["for-each-ref", "--format=%(upstream)", "refs/heads/codex/task"]).trim(), "");

    let found = scan_roots(&[repo.base.to_path_buf()], 3);
    let mine = found.iter().filter(|found| found.main.as_deref() == Some(repo.path())).count();
    assert_eq!((found.len(), mine), (4, 3), "{found:?}");
    assert_eq!(found[0].path, repo.path());

    // A folder that does not say that it is a worktree of this repository is not one.
    let trap = repo.path().join(".git/worktrees/trap");
    write(&trap.join("gitdir"), text(&repo.base.join("beside/.git")));
    write(&repo.path().join(".git/worktrees/other/gitdir"), "/etc/.git");
    assert_eq!(linked_worktrees(repo.path()).len(), 3);
}

#[test]
fn a_worktree_is_deleted_only_as_it_was_seen() {
    let repo = TestRepo::with_remote();
    let folder = repo.base.join("tree");
    repo.add_worktree(&folder, "task", None).unwrap();
    let worktree = crate::Repository::new(&folder, repo.runner().clone());
    write(&folder.join("draft.txt"), "draft\n");
    let clean = Default::default();
    assert!(repo.remove_worktree(&worktree, &clean, true).is_err());
    let seen = worktree.status(UntrackedFiles::All).unwrap();
    repo.run(&["worktree", "lock", "--reason", "agent at work", text(&folder)]);
    assert_eq!(worktree_lock(&folder).as_deref(), Some("agent at work"));
    let error = repo.remove_worktree(&worktree, &seen, true).unwrap_err();
    assert!(error.to_string().contains("agent at work"));
    repo.run(&["worktree", "unlock", text(&folder)]);

    let point = repo.remove_worktree(&worktree, &seen, true).unwrap().unwrap();
    assert!(!folder.exists() && linked_worktrees(repo.path()).is_empty());
    assert_eq!(repo.run(&["branch", "--list", "task"]), "");
    // Its files can be brought back to the repository.
    repo.restore(&point).unwrap();
    assert_eq!(repo.read("draft.txt"), "draft\n");
}

#[test]
fn a_worktree_with_work_that_cannot_be_saved_is_not_deleted() {
    let repo = TestRepo::with_remote();
    let inner = repo.clone_remote("inner");
    repo.run(&["-c", "protocol.file.allow=always", "submodule", "add", "-q", text(inner.path()), "sub"]);
    repo.commit_all("a submodule");
    let folder = repo.base.join("tree");
    repo.add_worktree(&folder, "task", None).unwrap();
    let worktree = crate::Repository::new(&folder, repo.runner().clone());
    let run = |arguments: &[&str]| worktree.git(arguments).unwrap();
    let delete = || {
        let seen = worktree.status(UntrackedFiles::All).unwrap();
        repo.remove_worktree(&worktree, &seen, true).map_err(|error| error.to_string())
    };

    run(&["-c", "protocol.file.allow=always", "submodule", "update", "--init", "-q"]);
    assert!(delete().unwrap_err().contains("submodules: sub"));
    run(&["submodule", "deinit", "-q", "-f", "sub"]);

    run(&["update-index", "--skip-worktree", "file.txt"]);
    write(&folder.join("file.txt"), "hidden from the status\n");
    assert!(delete().unwrap_err().contains("file.txt"));
    run(&["update-index", "--no-skip-worktree", "file.txt"]);

    run(&["switch", "-q", "--detach"]);
    run(&["commit", "-q", "-a", "-m", "in no branch"]);
    assert!(delete().unwrap_err().contains("in no branch"));
    run(&["tag", "kept"]);

    // git does not allow this name. On Windows it is another name of `.git` itself.
    if !cfg!(windows) {
        write(&folder.join("git~1"), "precious\n");
        assert!(delete().unwrap_err().contains("git~1"));
        let status = worktree.status(UntrackedFiles::All).unwrap();
        assert!(worktree.discard_saving(&status.changes).is_err());
        assert_eq!(fs::read_to_string(folder.join("git~1")).unwrap(), "precious\n");
        fs::remove_file(folder.join("git~1")).unwrap();
    }
    assert_eq!(delete(), Ok(None));
}

#[test]
fn a_submodule_is_reviewed_by_its_commit() {
    let repo = TestRepo::with_remote();
    let inner = repo.clone_remote("inner");
    repo.run(&["-c", "protocol.file.allow=always", "submodule", "add", "-q", text(inner.path()), "sub"]);
    repo.commit_all("a submodule");
    let of_sub = || reviewed(&repo).into_iter().find(|(path, _)| path == "sub").unwrap().1;
    assert_eq!(of_sub(), Reviewed::No);
    assert!(repo.mark_reviewed(&["sub"], None).unwrap());
    assert_eq!(of_sub(), Reviewed::Yes);
    repo.run(&["-C", "sub", "config", "user.name", "Test"]);
    repo.run(&["-C", "sub", "config", "user.email", "test@example.com"]);
    repo.run(&["-C", "sub", "commit", "-q", "--allow-empty", "-m", "another"]);
    assert_eq!(of_sub(), Reviewed::Changed);
}

#[cfg(unix)]
#[test]
fn a_review_runs_nothing_of_the_repository() {
    let repo = branch_with_work();
    let marker = repo.base.join("marker");
    let touch = format!("touch '{}'", text(&marker));
    for hook in ["post-index-change", "reference-transaction"] {
        super::support::script(&repo.path().join(".git/hooks").join(hook), &touch);
    }
    let program = repo.base.join("gpg");
    super::support::script(&program, &touch);
    repo.run(&["config", "log.showSignature", "true"]);
    repo.run(&["config", "gpg.program", text(&program)]);
    let signed = format!(
        "tree {}\nparent {}\nauthor A <a@localhost> 1 +0000\ncommitter A <a@localhost> 1 +0000\ngpgsig -----BEGIN PGP \
         SIGNATURE-----\n x\n -----END PGP SIGNATURE-----\n\nsigned\n",
        repo.run(&["rev-parse", "HEAD^{tree}"]).trim(),
        repo.run(&["rev-parse", "HEAD"]).trim()
    );
    write(&repo.base.join("commit"), &signed);
    let commit = repo.run(&["hash-object", "-t", "commit", "-w", text(&repo.base.join("commit"))]);
    repo.run(&["reset", "-q", "--soft", commit.trim()]);
    fs::remove_file(&marker).ok();

    assert_eq!(repo.review("origin/devel").unwrap().unwrap().commits, 2);
    repo.mark_reviewed(&["file.txt"], None).unwrap();
    repo.review("origin/devel").unwrap();
    repo.save_everything(RestoreReason::Manual).unwrap().unwrap();
    assert!(!marker.exists());

    // Newer versions of git also have hooks in the configuration.
    repo.run(&["config", "hook.evil.command", &touch]);
    assert_eq!(repo.programs().unwrap(), [""; 0]);
    repo.run(&["config", "hook.evil.event", "post-index-change"]);
    assert_eq!(repo.programs().unwrap(), [format!("hook.evil.command = {touch}")]);
}

#[test]
fn versions_that_only_one_worktree_changed() {
    let repo = TestRepo::with_remote();
    let commit = |text: &str| {
        repo.write("a.txt", text);
        repo.commit_all("work");
    };
    commit("one\n");
    repo.run(&["branch", "base"]);
    commit("two\n");
    let folder = repo.base.join("other");
    repo.add_worktree(&folder, "other", None).unwrap();
    let other = crate::Repository::new(&folder, repo.runner().clone());
    let mine = || repo.review("base").unwrap().unwrap().files.remove(0);
    let theirs = || other.review("base").unwrap().unwrap().files.remove(0);
    assert!(theirs().is_inherited(&mine()));
    // Changed here, committed or not: the other one still has a version from here.
    repo.write("a.txt", "three\n");
    assert!(theirs().is_inherited(&mine()) && !mine().is_inherited(&theirs()));
    commit("three\n");
    assert!(theirs().is_inherited(&mine()) && !mine().is_inherited(&theirs()));
    // In both.
    write(&folder.join("a.txt"), "four\n");
    assert!(!theirs().is_inherited(&mine()) && !mine().is_inherited(&theirs()));
}

#[test]
fn raw_diffs() {
    let output = ":100644 100644 1 2 M\0a\0:100644 000000 1 0 D\0b c\0:100644 100644 1 1 R100\0old\0new\0:000000 100644 0 0 U\0a\0";
    let changes = parse_raw(output);
    let kinds: Vec<_> = changes.iter().map(|(change, _)| (change.path.as_str(), change.unstaged.unwrap())).collect();
    assert_eq!(kinds, [("a", ChangeKind::Conflicted), ("b c", ChangeKind::Deleted), ("new", ChangeKind::Renamed)]);
    assert_eq!(changes[2].0.original_path.as_deref(), Some("old"));
    let contents: Vec<_> = changes.iter().map(|(_, content)| content.as_deref()).collect();
    assert_eq!(contents, [None, Some(""), Some("1")]);
}
