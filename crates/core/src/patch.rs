//! Staging, unstaging and discarding a single block of a diff.

use crate::i18n::localized;
use crate::{
    DiffHunk, ErrorKind, FileChange, GitError, MAX_DIFF_BYTES, Repository, RestorePoint, RestoreReason, RunOptions,
    parse_diff,
};

type Result<T> = std::result::Result<T, GitError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkAction {
    Stage,
    Unstage,
    Discard,
}

impl Repository {
    /// Acts on block `number` of a file's diff (with 3 lines of context): the staged one to unstage, the other one
    /// otherwise. If it is not like `seen` any more, nothing is done. A discarded block is saved first.
    pub fn apply_hunk(
        &self, change: &FileChange, action: HunkAction, number: usize, seen: &DiffHunk,
    ) -> Result<Option<RestorePoint>> {
        let what: &[&str] = if action == HunkAction::Unstage { &["-U3", "--cached"] } else { &["-U3"] };
        let output = self.raw_diff(what, change, None, MAX_DIFF_BYTES)?;
        let patch = single_hunk(&output.stdout, number).filter(|patch| {
            let files = parse_diff(patch);
            !output.truncated && files.len() == 1 && files[0].hunks.as_slice() == std::slice::from_ref(seen)
        });
        let Some(patch) = patch else {
            let message = localized("Nothing was done: the file has changed. Check it and try again.", &[]);
            return Err(GitError::with_kind(&["apply"], message, ErrorKind::Other));
        };
        let mut arguments = vec!["apply", "--whitespace=nowarn"];
        let mut point = None;
        match action {
            HunkAction::Stage => arguments.push("--cached"),
            HunkAction::Unstage => arguments.extend(["--cached", "--reverse"]),
            HunkAction::Discard => {
                point = self.save_restore_point(RestoreReason::Discard, std::slice::from_ref(change))?;
                arguments.push("--reverse");
            }
        }
        arguments.push("-");
        let globals = &["-c", "apply.ignoreWhitespace=no"];
        self.git_with(&arguments, RunOptions { globals, input: Some(patch), ..Default::default() })?;
        Ok(point)
    }
}

/// The bytes of a patch with only one of its blocks, and without the changes of mode. `None` if there is no such block or
/// the file is new, deleted, renamed or two in one.
pub(crate) fn single_hunk(diff: &[u8], number: usize) -> Option<Vec<u8>> {
    let mut patch = Vec::new();
    let (mut hunks, mut files) = (0, 0);
    let mut lines = diff.split_inclusive(|&byte| byte == b'\n').peekable();
    while let Some(line) = lines.next() {
        if line.starts_with(b"@@ ") {
            let header = DiffHunk::from_header(&String::from_utf8_lossy(line))?;
            let (mut old, mut new) = (header.old_count, header.new_count);
            let is_wanted = hunks == number;
            hunks += 1;
            let mut keep = |line: &[u8]| {
                if is_wanted {
                    patch.extend_from_slice(line);
                }
            };
            keep(line);
            while old > 0 || new > 0 {
                let line = lines.next()?;
                match line.first()? {
                    b'+' => new = new.checked_sub(1)?,
                    b'-' => old = old.checked_sub(1)?,
                    b'\\' => {}
                    _ => (old, new) = (old.checked_sub(1)?, new.checked_sub(1)?),
                }
                keep(line);
            }
            while let Some(line) = lines.next_if(|line| line.starts_with(b"\\")) {
                keep(line);
            }
            continue;
        }
        let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| line.starts_with(prefix.as_bytes()));
        if starts(&["new file ", "deleted file ", "rename ", "copy ", "Binary ", "GIT binary "]) {
            return None;
        }
        files += usize::from(line.starts_with(b"diff "));
        if starts(&["diff ", "--- ", "+++ "]) {
            patch.extend_from_slice(line);
        }
    }
    (files == 1 && number < hunks).then_some(patch)
}
