use crate::branch::{FORMAT, parse_branches};
use crate::conflict::is_marker;
use crate::diff::{header_paths, unquoted};
use crate::error::{classify, without_progress};
use crate::i18n::{TRANSLATIONS, translate};
use crate::status::parse_status;
use crate::weburl::{pull_request_url, ssh_host, web_url};
use crate::*;

// MARK: Status

fn change(path: &str, staged: Option<ChangeKind>, unstaged: Option<ChangeKind>) -> FileChange {
    FileChange::new(path, staged, unstaged)
}

#[test]
fn status_headers_and_all_entry_types() {
    let records = [
        "# branch.oid 1234567890abcdef",
        "# branch.head PROJ-898",
        "# branch.upstream origin/PROJ-898",
        "# branch.ab +2 -1",
        "1 .M N... 100644 100644 100644 aaa bbb src/form/validator.ts",
        "1 A. N... 000000 100644 100644 000 ccc src/folder with spaces/índice.ts",
        "2 R. N... 100644 100644 100644 ddd eee R100 src/new.ts",
        "src/old.ts",
        "u UU N... 100644 100644 100644 100644 f1 f2 f3 package.json",
        "? notes.md",
        "",
    ];
    let status = parse_status(records.join("\0").as_bytes());
    let expected = HeadState {
        branch: Some("PROJ-898".into()),
        commit: Some("1234567890abcdef".into()),
        upstream: Some("origin/PROJ-898".into()),
        ahead: 2,
        behind: 1,
        upstream_gone: false,
    };
    assert_eq!(status.head, expected);
    let conflicted = Some(ChangeKind::Conflicted);
    assert_eq!(
        status.changes,
        [
            change("src/form/validator.ts", None, Some(ChangeKind::Modified)),
            change("src/folder with spaces/índice.ts", Some(ChangeKind::Added), None),
            FileChange {
                original_path: Some("src/old.ts".into()),
                ..change("src/new.ts", Some(ChangeKind::Renamed), None)
            },
            FileChange { conflict: Some(ConflictKind::BothModified), ..change("package.json", conflicted, conflicted) },
            change("notes.md", None, Some(ChangeKind::Untracked)),
        ]
    );
    fn paths<'a>(changes: impl Iterator<Item = &'a FileChange>) -> Vec<&'a str> {
        changes.map(|change| change.path.as_str()).collect()
    }
    assert_eq!(paths(status.staged()), ["src/folder with spaces/índice.ts", "src/new.ts"]);
    assert_eq!(paths(status.unstaged()), ["src/form/validator.ts", "notes.md"]);
    assert_eq!(paths(status.conflicted()), ["package.json"]);
}

#[test]
fn status_detached_and_initial_head() {
    let status = parse_status(b"# branch.oid (initial)\0# branch.head (detached)\0");
    assert_eq!(status.head.commit, None);
    assert!(status.head.is_detached() && status.is_clean());
}

#[test]
fn status_conflict_kinds() {
    use ConflictKind::*;
    for (code, kind, ours, theirs) in [
        ("DD", BothDeleted, false, false),
        ("AU", AddedByUs, true, false),
        ("UD", DeletedByThem, true, false),
        ("UA", AddedByThem, false, true),
        ("DU", DeletedByUs, false, true),
        ("AA", BothAdded, true, true),
        ("UU", BothModified, true, true),
    ] {
        let record = format!("u {code} N... 100644 100644 100644 100644 a b c f.txt\0");
        let change = &parse_status(record.as_bytes()).changes[0];
        assert!(change.conflict == Some(kind) && change.is_conflicted(), "{code}");
        assert_eq!((kind.ours_exists(), kind.theirs_exists()), (ours, theirs), "{code}");
    }
}

#[test]
fn status_newlines_and_nested_repositories() {
    let changes = parse_status(b"1 .M N... 100644 100644 100644 a b line\nbreak.txt\0? nested/\0").changes;
    assert_eq!(changes[0].path, "line\nbreak.txt");
    assert_eq!(changes[1].path, "nested/");
    assert_eq!(changes[1].file_name(), "nested");
    assert!(changes[1].is_directory() && changes[1].is_untracked() && !changes[0].is_directory());
}

/// `branch.upstream` without `branch.ab`: the remote branch was deleted.
#[test]
fn status_gone_upstream() {
    let gone = parse_status(b"# branch.oid abc\0# branch.head PROJ-1\0# branch.upstream origin/PROJ-1\0").head;
    assert!(gone.upstream.as_deref() == Some("origin/PROJ-1") && gone.upstream_gone);
    let present = parse_status(b"# branch.head PROJ-1\0# branch.upstream origin/PROJ-1\0# branch.ab +0 -0\0").head;
    assert!(!present.upstream_gone);
    assert!(!parse_status(b"# branch.head PROJ-1\0").head.upstream_gone);
}

/// The app stores the last status to show something at once on the next launch.
#[test]
fn status_survives_a_cache_with_missing_fields() {
    let status: RepoStatus =
        serde_json::from_str(r#"{"head":{"ahead":3},"changes":[{"path":"a","staged":"modified"}]}"#).unwrap();
    assert!(status.head.ahead == 3 && status.changes[0].conflict.is_none() && status.staged().count() == 1);
    let again: RepoStatus = serde_json::from_str(&serde_json::to_string(&status).unwrap()).unwrap();
    assert_eq!(again, status);
}

// MARK: Branches

#[test]
fn branches_local_and_remote() {
    let lines = [
        [
            "refs/heads/PROJ-898",
            "PROJ-898",
            "abc1234",
            "origin/PROJ-898",
            "ahead 2, behind 1",
            "*",
            "1760000000",
            "fix: PROJ-898 something",
        ],
        ["refs/heads/old", "old", "def5678", "origin/old", "gone", " ", "1750000000", "feat: x"],
        ["refs/remotes/origin/HEAD", "origin", "abc1234", "", "", " ", "1760000000", ""],
        ["refs/remotes/origin/main", "origin/main", "999aaaa", "", "", " ", "1760000001", "Merge"],
    ];
    let branches = parse_branches(&(lines.map(|fields| fields.join("\0")).join("\n") + "\n"));
    assert_eq!(
        branches.iter().map(|branch| branch.name.as_str()).collect::<Vec<_>>(),
        ["PROJ-898", "old", "origin/main"]
    );
    let current = &branches[0];
    assert!(current.is_current && current.ahead == 2 && current.behind == 1 && !current.is_remote());
    assert_eq!(current.subject, "fix: PROJ-898 something");
    assert_eq!(current.last_commit, Some(1_760_000_000));
    assert!(branches[1].upstream_gone);
    let remote = &branches[2];
    assert!(remote.is_remote() && remote.remote() == Some("origin") && remote.local_name() == "main");
    assert!(FORMAT.contains("%00") && !FORMAT.contains(' '));
}

/// A subject ending in "\r" must not merge its record with the next one.
#[test]
fn branch_subjects_ending_in_carriage_return() {
    let lines = [
        ["refs/heads/a", "a", "abc1234", "", "", "*", "1760000000", "windows subject\r"],
        ["refs/heads/b", "b", "def5678", "", "", " ", "1750000000", "next"],
    ];
    let branches = parse_branches(&(lines.map(|fields| fields.join("\0")).join("\n") + "\n"));
    assert_eq!(branches.len(), 2);
    assert_eq!(branches[0].subject, "windows subject");
}

// MARK: Diffs

fn kinds(lines: &[DiffLine]) -> Vec<LineKind> {
    lines.iter().map(|line| line.kind).collect()
}

fn texts(lines: &[DiffLine]) -> Vec<&str> {
    lines.iter().map(|line| line.text.as_str()).collect()
}

#[test]
fn diff_hunks_with_line_numbers() {
    use LineKind::*;
    let diff = "diff --git a/src/a.ts b/src/a.ts\nindex 111..222 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n\
        @@ -10,4 +10,5 @@ function main() {\n const a = 1\n-const x = validate(input)\n\
        +const x = validate(input, rules)\n+const y = 2\n return x\n\\ No newline at end of file\n\
        @@ -40 +41 @@\n-old\n+new\n";
    let files = parse_diff(diff.as_bytes());
    assert_eq!(files.len(), 1);
    let file = &files[0];
    assert_eq!(file.path(), Some("src/a.ts"));
    assert!(file.hunks.len() == 2 && file.additions() == 3 && file.deletions() == 2);

    let lines = &file.hunks[0].lines;
    assert_eq!(kinds(lines), [Context, Removed, Added, Added, Context, NoNewline]);
    assert_eq!(lines[5].text, "\\ No newline at end of file");
    assert_eq!((lines[0].old_number, lines[0].new_number), (Some(10), Some(10)));
    assert_eq!((lines[1].old_number, lines[1].new_number), (Some(11), None));
    assert_eq!(lines[3].new_number, Some(12));
    assert_eq!((lines[4].old_number, lines[4].new_number), (Some(12), Some(13)));

    let second = &file.hunks[1];
    assert_eq!((second.old_start, second.old_count, second.new_start), (40, 1, 41));
}

#[test]
fn diff_new_deleted_and_binary_files() {
    let diff = "diff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n\
        @@ -0,0 +1 @@\n+hello\ndiff --git a/logo.png b/logo.png\nBinary files a/logo.png and b/logo.png differ\n\
        diff --git a/gone b/gone\ndeleted file mode 100644\n";
    let files = parse_diff(diff.as_bytes());
    assert_eq!(files.len(), 3);
    assert!(files[0].old_path.is_none() && files[0].path() == Some("new.txt") && files[0].additions() == 1);
    assert_eq!(files[0].new_mode.as_deref(), Some("100644"));
    // Binary diffs have no ---/+++ lines: the path comes from the header.
    assert!(files[1].is_binary && files[1].hunks.is_empty() && files[1].path() == Some("logo.png"));
    assert!(files[2].new_path.is_none() && files[2].path() == Some("gone"));
}

/// `diff.suppressBlankEmpty` writes blank context lines as empty lines.
#[test]
fn diff_blank_context_lines_keep_numbering() {
    use LineKind::*;
    let files = parse_diff(b"diff --git a/e b/e\n--- a/e\n+++ b/e\n@@ -1,4 +1,4 @@\n l1\n\n l3\n-l4\n+X\n");
    let lines = &files[0].hunks[0].lines;
    assert_eq!(kinds(lines), [Context, Context, Context, Removed, Added]);
    assert_eq!((lines[2].old_number, lines[2].new_number), (Some(3), Some(3)));
    assert_eq!((lines[3].old_number, lines[4].new_number), (Some(4), Some(4)));
}

#[test]
fn diff_lines_that_look_like_headers() {
    use LineKind::*;
    let files = parse_diff(b"diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n--- a\n-+++ b\n+++ c\n+@@ d\n");
    let lines = &files[0].hunks[0].lines;
    assert_eq!(kinds(lines), [Removed, Removed, Added, Added]);
    assert_eq!(texts(lines), ["-- a", "+++ b", "++ c", "@@ d"]);
}

#[test]
fn diff_no_newline_marker_in_the_middle() {
    use LineKind::*;
    let files =
        parse_diff(b"diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1,2 @@\n-a\n\\ No newline at end of file\n+a\n+b\n");
    assert_eq!(kinds(&files[0].hunks[0].lines), [Removed, NoNewline, Added, Added]);
}

#[test]
fn diff_windows_line_endings() {
    let files = parse_diff(
        b"diff --git a/f b/f\nnew file mode 100644\n--- /dev/null\n+++ b/f\n@@ -0,0 +1,2 @@\n+one\r\n+two\r\n",
    );
    assert_eq!(texts(&files[0].hunks[0].lines), ["one", "two"]);
}

#[test]
fn diff_quoted_paths() {
    let diff = r#"diff --git "a/\303\255ndice \"q\".txt" "b/\303\255ndice \"q\".txt""#.to_owned()
        + "\n--- \"a/\\303\\255ndice \\\"q\\\".txt\"\t\n+++ \"b/\\303\\255ndice \\\"q\\\".txt\"\t\n@@ -1 +1 @@\n-1\n+2\n";
    let file = &parse_diff(diff.as_bytes())[0];
    assert_eq!(file.old_path.as_deref(), Some("índice \"q\".txt"));
    assert_eq!(file.new_path.as_deref(), Some("índice \"q\".txt"));
    assert_eq!(unquoted(r#""tab\there\\""#), "tab\there\\");
    // Malformed names never panic.
    for text in ["\"", "\"\\", "\"\\3", "\"\\39\"", "\"a"] {
        unquoted(text);
        header_paths(text);
    }
}

#[test]
fn diff_paths_with_spaces_and_trailing_tab() {
    let diff = "diff --git a/sp ace.txt b/sp ace.txt\nold mode 100644\nnew mode 100755\n\
        diff --git a/x y.bin b/x y.bin\nBinary files a/x y.bin and b/x y.bin differ\n\
        diff --git a/sp ace.txt b/sp ace.txt\n--- a/sp ace.txt\t\n+++ b/sp ace.txt\t\n@@ -1 +1 @@\n-1\n+2\n";
    let files = parse_diff(diff.as_bytes());
    let paths: Vec<_> = files.iter().filter_map(FileDiff::path).collect();
    assert_eq!(paths, ["sp ace.txt", "x y.bin", "sp ace.txt"]);
    assert!(files[0].is_mode_change_only());
    assert_eq!((files[0].old_mode.as_deref(), files[0].new_mode.as_deref()), (Some("100644"), Some("100755")));
    assert_eq!(header_paths("a/old name b/new name").1.as_deref(), Some("new name"));
    assert_eq!(header_paths("a/ñ b/ñ"), (Some("ñ".into()), Some("ñ".into())));
}

#[test]
fn diff_renames_and_copies() {
    let diff = "diff --git a/a.txt b/b.txt\nsimilarity index 100%\nrename from a.txt\nrename to b.txt\n\
        diff --git a/c.txt \"b/d\\tx.txt\"\ncopy from c.txt\ncopy to \"d\\tx.txt\"\n";
    let files = parse_diff(diff.as_bytes());
    assert_eq!((files[0].old_path.as_deref(), files[0].new_path.as_deref()), (Some("a.txt"), Some("b.txt")));
    assert_eq!((files[1].old_path.as_deref(), files[1].new_path.as_deref()), (Some("c.txt"), Some("d\tx.txt")));
}

#[test]
fn diff_skips_combined_diffs() {
    let diff = "diff --cc f\nindex 1,2..0\n--- a/f\n+++ b/f\n@@@ -1,1 -1,1 +1,5 @@@\n++<<<<<<< HEAD\n\
        diff --git a/g b/g\n--- a/g\n+++ b/g\n@@ -1 +1 @@\n-1\n+2\n";
    let files = parse_diff(diff.as_bytes());
    assert!(files.len() == 1 && files[0].path() == Some("g"));
    assert!(parse_diff(b"").is_empty());
}

// MARK: Conflicts

const CONFLICT: &str = "import a\n<<<<<<< HEAD\nconst x = 1\n||||||| base\nconst x = 0\n=======\nconst x = 2\n\
    const y = 3\n>>>>>>> devel\nend\n";

fn only_block(text: &str) -> ConflictBlock {
    let file = ConflictFile::parse(text, 7);
    assert_eq!(file.blocks().count(), 1);
    file.blocks().next().unwrap().clone()
}

#[test]
fn conflict_blocks_with_base() {
    assert_eq!(ConflictFile::parse(CONFLICT, 7).segments.len(), 3);
    let block = only_block(CONFLICT);
    assert_eq!(block.ours, ["const x = 1"]);
    assert_eq!(block.base.unwrap(), ["const x = 0"]);
    assert_eq!(block.theirs, ["const x = 2", "const y = 3"]);
    assert_eq!((block.ours_label.as_str(), block.theirs_label.as_str()), ("HEAD", "devel"));
}

#[test]
fn conflict_choices() {
    let file = ConflictFile::parse(CONFLICT, 7);
    assert_eq!(file.resolved(&[Some(Choice::Ours)]), "import a\nconst x = 1\nend\n");
    assert_eq!(file.resolved(&[Some(Choice::Theirs)]), "import a\nconst x = 2\nconst y = 3\nend\n");
    assert_eq!(file.resolved(&[Some(Choice::Both)]), "import a\nconst x = 1\nconst x = 2\nconst y = 3\nend\n");
    // Without a choice, the text stays as it was.
    assert_eq!(file.resolved(&[None]), CONFLICT);
    assert_eq!(file.resolved(&[]), CONFLICT);
}

#[test]
fn conflict_keeps_windows_line_endings() {
    let text = "a\r\n<<<<<<< HEAD\r\nmine\r\n=======\r\ntheirs\r\n>>>>>>> devel\r\nend\r\n";
    assert_eq!(only_block(text).theirs_label, "devel");
    assert_eq!(ConflictFile::parse(text, 7).resolved(&[Some(Choice::Theirs)]), "a\r\ntheirs\r\nend\r\n");
}

#[test]
fn conflict_text_without_blocks_is_unchanged() {
    for text in ["a\nb", "", "\n", "a\n\n", "<<<<<<< HEAD\nunfinished\n=======\n"] {
        let file = ConflictFile::parse(text, 7);
        assert_eq!(file.blocks().count(), 0);
        assert_eq!(file.resolved(&[]), text);
    }
}

/// A Markdown setext underline is content, not the `=======` separator, and a `<<<<<<<<<<` line must not open a block
/// that swallows the real one.
#[test]
fn conflict_longer_runs_are_content() {
    let text = "<<<<<<< HEAD\nTitle\n==========\n=======\nOther\n>>>>>>> branch\n";
    assert_eq!(only_block(text).ours, ["Title", "=========="]);
    assert_eq!(only_block(text).theirs, ["Other"]);
    assert_eq!(ConflictFile::parse(text, 7).resolved(&[Some(Choice::Ours)]), "Title\n==========\n");

    let text = "<<<<<<<<<< art\n<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x\n";
    only_block(text);
    assert_eq!(ConflictFile::parse(text, 7).resolved(&[Some(Choice::Theirs)]), "<<<<<<<<<< art\nb\n");
}

/// git writes longer inner markers into the base of a recursive merge.
#[test]
fn conflict_inner_markers_in_base_are_content() {
    let block = only_block(
        "<<<<<<< HEAD\nours\n||||||| merged common ancestors\n<<<<<<<<< Temporary merge branch 1\nbase 1\n=========\n\
         base 2\n>>>>>>>>> Temporary merge branch 2\n=======\ntheirs\n>>>>>>> other\n",
    );
    assert_eq!(block.ours, ["ours"]);
    assert_eq!(block.base.unwrap().len(), 5);
    assert_eq!(block.theirs, ["theirs"]);
    assert_eq!(block.theirs_label, "other");
}

#[test]
fn conflict_marker_rules() {
    assert!(is_marker("=======", b'=', 7, false));
    assert!(is_marker("=======\r", b'=', 7, false));
    assert!(!is_marker("======= x", b'=', 7, false));
    assert!(is_marker("<<<<<<< HEAD", b'<', 7, true));
    assert!(!is_marker("<<<<<<<HEAD", b'<', 7, true));
    assert!(!is_marker("<<<<<<<<", b'<', 7, true));
    assert_eq!(ConflictFile::parse("<<<<<<<<< a\nx\n=========\ny\n>>>>>>>>> b\n", 9).blocks().count(), 1);
}

// MARK: Errors

#[test]
fn classifies_errors() {
    use ErrorKind::*;
    for (stderr, kind) in [
        (" ! [remote rejected] devel -> devel (pre-receive hook declined)", PushRejectedByServer),
        (" ! [rejected]        feat -> feat (fetch first)", PushNeedsPull),
        (
            "git@bitbucket.org: Permission denied (publickey).\nfatal: Could not read from remote repository.",
            Authentication,
        ),
        ("ssh: Could not resolve hostname bitbucket.org", Network),
        (
            "error: Your local changes to the following files would be overwritten by checkout:",
            LocalChangesWouldBeOverwritten,
        ),
        ("hint: You have divergent branches and need to specify how to reconcile them.", DivergentBranches),
        ("nothing to commit, working tree clean", NothingToCommit),
        ("fatal: something odd", Other),
        // Names echoed in messages do not decide the kind.
        ("fatal: invalid reference: fix-conflict-handling", Other),
        ("error: pathspec 'lint-staged-upgrade' did not match any file(s) known to git", Other),
        (" ! [rejected]        v1 -> v1 (would clobber existing tag)", Other),
        // pull.ff=only
        (
            "hint: Diverging branches can't be fast-forwarded, you need to either:\nfatal: Not possible to fast-forward, aborting.",
            DivergentBranches,
        ),
        ("ERROR: Repository not found.\nfatal: Could not read from remote repository.", RemoteRepositoryNotFound),
        ("fatal: repository 'https://example.com/a/b.git/' not found", RemoteRepositoryNotFound),
        ("remote: Permission to a/b.git denied to someone.\nfatal: unable to access", Authentication),
        ("fatal: unable to access 'https://x.invalid/a.git/': Could not resolve host: x.invalid", Network),
        (
            "CONFLICT (content): Merge conflict in a.txt\nAutomatic merge failed; fix conflicts and then commit the result.",
            Conflicts,
        ),
        (
            "error: could not apply 1234567... msg\nhint: Resolve all conflicts manually, mark them as resolved with",
            Conflicts,
        ),
        ("error: You have not concluded your merge (MERGE_HEAD exists).", OperationInProgress),
        ("✖ lint-staged failed due to a git error.", HookFailed),
        ("husky - pre-commit script failed (code 1)", HookFailed),
        ("husky - pre-commit hook exited with code 1 (error)", HookFailed),
    ] {
        assert_eq!(classify(stderr), kind, "{stderr}");
    }
}

#[test]
fn error_details_drop_progress() {
    let stderr = "Receiving objects:  10% (1/10)\rReceiving objects: 100% (10/10), done.\n\
        remote: Counting objects: 5, done.\nTotal 5 (delta 0)\nfatal: the real error\n";
    assert_eq!(GitError::new(&["fetch"], 1, stderr).details(), "fatal: the real error");
    assert_eq!(without_progress("Total failure"), "Total failure");
}

#[test]
fn messages_are_translated() {
    let spanish = |text: &str, arguments: &[&str]| translate(text, Language::Spanish, arguments);
    assert_eq!(spanish("There are conflicts to resolve.", &[]), "Hay conflictos que resolver.");
    assert_eq!(spanish("git {} failed (code {}).", &["push", "3"]), "git push falló (código 3).");
    assert_eq!(translate("git {} failed (code {}).", Language::English, &["push", "3"]), "git push failed (code 3).");
    for (english, spanish) in TRANSLATIONS {
        assert_eq!(english.matches("{}").count(), spanish.matches("{}").count(), "{english}");
        assert_ne!(english, spanish);
    }
    // Every message in the code has a translation.
    let code = [include_str!("../error.rs"), include_str!("../repository.rs")].concat();
    for piece in code.split("localized(").skip(1) {
        let Some(message) = piece.trim_start().strip_prefix('"').and_then(|rest| rest.split('"').next()) else {
            continue;
        };
        assert!(TRANSLATIONS.iter().any(|(english, _)| *english == message), "not translated: {message}");
    }
    for (locale, language) in [
        ("es-ES", Language::Spanish),
        ("es_MX.UTF-8", Language::Spanish),
        ("es", Language::Spanish),
        ("en-US", Language::English),
        ("est", Language::English),
        ("", Language::English),
    ] {
        assert_eq!(Language::from_locale(locale), language, "{locale}");
    }
}

/// A quiet `pre-push` hook is not "the remote": the message says how long git printed nothing.
#[test]
fn timeout_messages_name_the_silence() {
    use std::time::Duration;
    let idle = GitError::timed_out(&["push"], Some(Duration::from_secs(900)));
    assert!(idle.kind() == ErrorKind::Timeout && idle.to_string().contains("15 minutes"));
    assert!(GitError::timed_out(&["fetch"], Some(Duration::from_secs(30))).to_string().contains("30 seconds"));
    assert_eq!(GitError::timed_out(&["x"], None).to_string(), "git took too long and was stopped.");
}

// MARK: Web addresses

#[test]
fn web_addresses_of_remotes() {
    for (remote, expected) in [
        ("git@bitbucket.org:acme/widgets.git", "https://bitbucket.org/acme/widgets"),
        ("ssh://git@bitbucket.org/acme/widgets.git", "https://bitbucket.org/acme/widgets"),
        ("https://user@bitbucket.org/acme/widgets.git", "https://bitbucket.org/acme/widgets"),
        ("https://user:s3cret@github.com/a/b.git", "https://github.com/a/b"),
        ("https://user:p@ss@github.com/a/b.git", "https://github.com/a/b"),
        ("http://user:s3cret@git.example.com:8080/a/b.git", "http://git.example.com:8080/a/b"),
        ("ssh://git@git.example.com:7999/proj/repo.git", "https://git.example.com/proj/repo"),
        ("org-123@github.com:a/b.git", "https://github.com/a/b"),
        ("github.com:a/b", "https://github.com/a/b"),
        ("https://github.com/a/b/", "https://github.com/a/b"),
        ("https://dev.azure.com/org/My%20Project/_git/repo", "https://dev.azure.com/org/My%20Project/_git/repo"),
        ("https://[::1]:8443/a/b.git", "https://[::1]:8443/a/b"),
    ] {
        assert_eq!(web_url(remote, |_| None).as_deref(), Some(expected), "{remote}");
    }
    for remote in [
        "/srv/repos/a.git",
        "./relative/path",
        "../x:y",
        "file:///srv/a.git",
        "https://host",
        "git@ssh.dev.azure.com:v3/org/repo",
        "https:///a/b",
        "https://ho st/a/b",
        "",
    ] {
        assert_eq!(web_url(remote, |_| None), None, "{remote}");
    }
    #[cfg(windows)]
    for remote in [r"C:\repos\a.git", "C:/repos/a.git"] {
        assert_eq!(web_url(remote, |_| None), None, "{remote}");
    }
}

/// SSH host aliases resolve through `~/.ssh/config` (injected here), and SSH-only endpoints map to the web host.
#[test]
fn web_addresses_of_ssh_hosts() {
    for (remote, expected) in [
        ("git@github-work:org/repo.git", "https://github.com/org/repo"),
        ("ssh://git@github-work/org/repo.git", "https://github.com/org/repo"),
        ("git@unknown-alias:org/repo.git", "https://unknown-alias/org/repo"),
        ("ssh://git@ssh.github.com:443/org/repo.git", "https://github.com/org/repo"),
        ("ssh://git@altssh.gitlab.com:443/group/sub/repo.git", "https://gitlab.com/group/sub/repo"),
        ("ssh://git@altssh.bitbucket.org:443/team/repo.git", "https://bitbucket.org/team/repo"),
        ("git@ssh.dev.azure.com:v3/org/project/repo", "https://dev.azure.com/org/project/_git/repo"),
        ("https://github-work/org/repo.git", "https://github-work/org/repo"),
    ] {
        let resolve = |host: &str| (host == "github-work").then(|| "github.com".to_owned());
        assert_eq!(web_url(remote, resolve).as_deref(), Some(expected), "{remote}");
    }
    assert_eq!(ssh_host("git@github-work:org/repo.git").as_deref(), Some("github-work"));
    assert_eq!(ssh_host("ssh://git@host:22/a/b").as_deref(), Some("host"));
    assert_eq!(ssh_host("https://github.com/a/b"), None);
    assert_eq!(ssh_host("/srv/a.git"), None);
}

#[test]
fn pull_request_addresses() {
    for (web, branch, expected) in [
        (
            "https://bitbucket.org/acme/widgets",
            "feature/PROJ-1070",
            "https://bitbucket.org/acme/widgets/pull-requests/new?source=feature/PROJ-1070&t=1",
        ),
        ("https://github.com/a/b", "x", "https://github.com/a/b/compare/x?expand=1"),
        ("https://github.com/a/b", "fix#1", "https://github.com/a/b/compare/fix%231?expand=1"),
        ("https://github.com/a/b", "a&b+ñ", "https://github.com/a/b/compare/a%26b%2B%C3%B1?expand=1"),
        (
            "https://gitlab.com/a/b",
            "feature/x",
            "https://gitlab.com/a/b/-/merge_requests/new?merge_request%5Bsource_branch%5D=feature/x",
        ),
    ] {
        assert_eq!(pull_request_url(web, branch).as_deref(), Some(expected));
    }
    assert!(pull_request_url("https://gitlab.example.com/a/b", "x").is_some());
    assert!(pull_request_url("https://git.example.com/a/b", "x").is_none());
    assert_eq!(HostingService::from_web_url("https://github.example.com/a/b"), Some(HostingService::GitHub));
}

// MARK: Fuzzy search

#[test]
fn fuzzy_subsequences_ignoring_case_and_accents() {
    assert!(fuzzy_score("pj898", "PROJ-898").is_some());
    assert!(fuzzy_score("indice", "PROJ-1048-índice-implement").is_some());
    assert!(fuzzy_score("ÍNDICE", "indice").is_some());
    assert!(fuzzy_score("xyz", "PROJ-898").is_none());
    // Words in another order are found, after those in order.
    assert!(fuzzy_score("api work", "work api").is_some());
    assert!(fuzzy_score("work api", "work api") > fuzzy_score("api work", "work api"));
    assert!(fuzzy_score("api xyz", "work api").is_none());
    assert_eq!(fuzzy_score("", "anything"), Some(0));
}

#[test]
fn fuzzy_ranks_better_matches_first() {
    let items = ["feature/PROJ-1070-something", "devel", "origin/devel", "PROJ-898", "release"];
    assert_eq!(fuzzy_filter(items, "dev", |item| item)[..2], ["devel", "origin/devel"]);
    assert_eq!(fuzzy_filter(items, "898", |item| item), ["PROJ-898"]);
    assert_eq!(fuzzy_filter(items, "  ", |item| item), items);
}

/// A Markdown title underlined with seven `=` is like the marker between both versions.
#[test]
fn conflicts_that_cannot_be_split() {
    let parse = |text: &str| ConflictFile::parse(text, 7);
    let conflict = "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> other\n";
    assert!(!parse(conflict).is_ambiguous);
    // Outside of a conflict it is only a title.
    assert!(!parse(&format!("Install\n=======\n{conflict}")).is_ambiguous);
    assert!(parse("<<<<<<< HEAD\nInstall\n=======\nours\n=======\ntheirs\n>>>>>>> other\n").is_ambiguous);
    assert!(parse("<<<<<<< HEAD\nours\n=======\n>>>>>>> quoted\ntheirs\n>>>>>>> other\n").is_ambiguous);
    assert!(parse("<<<<<<< HEAD\nours\n=======\ntheirs\n").is_ambiguous);
}

#[test]
fn finds_what_is_left_of_a_conflict() {
    assert!(has_conflict_markers("a\n<<<<<<< HEAD\nb\n"));
    assert!(has_conflict_markers("a\r\n>>>>>>> other\r\nb"));
    assert!(has_conflict_markers("<<<<<<<<<<<<<< HEAD\n"));
    assert!(!has_conflict_markers("Title\n=======\n> quote\n<<<<<< six\n"));
}
