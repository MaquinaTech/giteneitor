use std::hash::{DefaultHasher, Hash, Hasher};

use serde::{Deserialize, Serialize};

/// Kind of change of a file, in the index or in the working tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Conflicted,
}

impl ChangeKind {
    /// Short letter for the UI (M, A, D…).
    pub fn letter(self) -> char {
        match self {
            Self::Modified => 'M',
            Self::Added => 'A',
            Self::Deleted => 'D',
            Self::Renamed => 'R',
            Self::Copied => 'C',
            Self::TypeChanged => 'T',
            Self::Untracked => 'U',
            Self::Conflicted => '!',
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            b'M' => Self::Modified,
            b'A' => Self::Added,
            b'D' => Self::Deleted,
            b'R' => Self::Renamed,
            b'C' => Self::Copied,
            b'T' => Self::TypeChanged,
            b'U' => Self::Conflicted,
            _ => return None,
        })
    }
}

/// Which sides of a merge touched a conflicted file (porcelain v2 `u` records).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConflictKind {
    /// `DD`: both sides deleted it.
    BothDeleted,
    /// `AU`: added by us only.
    AddedByUs,
    /// `UD`: deleted by them, modified by us.
    DeletedByThem,
    /// `UA`: added by them only.
    AddedByThem,
    /// `DU`: deleted by us, modified by them.
    DeletedByUs,
    /// `AA`: added by both sides.
    BothAdded,
    /// `UU`: modified by both sides.
    BothModified,
}

impl ConflictKind {
    fn from_code(code: &str) -> Option<Self> {
        Some(match code {
            "DD" => Self::BothDeleted,
            "AU" => Self::AddedByUs,
            "UD" => Self::DeletedByThem,
            "UA" => Self::AddedByThem,
            "DU" => Self::DeletedByUs,
            "AA" => Self::BothAdded,
            "UU" => Self::BothModified,
            _ => return None,
        })
    }

    /// Our side (the current branch) has a version of the file.
    pub fn ours_exists(self) -> bool {
        !matches!(self, Self::BothDeleted | Self::AddedByThem | Self::DeletedByUs)
    }

    /// Their side (the branch being merged) has a version of the file.
    pub fn theirs_exists(self) -> bool {
        !matches!(self, Self::BothDeleted | Self::AddedByUs | Self::DeletedByThem)
    }
}

/// A changed file. `staged` describes the index and `unstaged` the working tree. Paths use `/` on every system.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub path: String,
    /// Original path of a rename or copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<ChangeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unstaged: Option<ChangeKind>,
    /// Details of a conflicted file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<ConflictKind>,
}

impl FileChange {
    pub fn new(path: impl Into<String>, staged: Option<ChangeKind>, unstaged: Option<ChangeKind>) -> Self {
        Self { path: path.into(), original_path: None, staged, unstaged, conflict: None }
    }

    pub fn is_conflicted(&self) -> bool {
        self.staged == Some(ChangeKind::Conflicted) || self.unstaged == Some(ChangeKind::Conflicted)
    }

    pub fn is_untracked(&self) -> bool {
        self.unstaged == Some(ChangeKind::Untracked)
    }

    /// An untracked directory: git lists nested repositories this way (`sub/`).
    pub fn is_directory(&self) -> bool {
        self.path.ends_with('/')
    }

    /// A file with both staged and unstaged changes.
    pub fn is_partially_staged(&self) -> bool {
        self.staged.is_some() && self.unstaged.is_some() && !self.is_conflicted()
    }

    pub fn file_name(&self) -> &str {
        let path = self.path.trim_end_matches('/');
        path.rsplit('/').next().unwrap_or(path)
    }
}

/// Current branch and how it relates to its upstream.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HeadState {
    /// `None` when HEAD is detached.
    pub branch: Option<String>,
    /// `None` in a repository without commits.
    pub commit: Option<String>,
    pub upstream: Option<String>,
    /// Commits to push. While `upstream_gone`, the commits that are on no remote branch at all.
    pub ahead: u32,
    pub behind: u32,
    /// The branch has an upstream whose remote branch no longer exists (deleted on the server, e.g. after its pull
    /// request was merged, and pruned by a fetch). There is nothing to pull; pushing publishes the branch again.
    pub upstream_gone: bool,
}

impl HeadState {
    pub fn is_detached(&self) -> bool {
        self.branch.is_none()
    }
}

/// State of a repository.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoStatus {
    pub head: HeadState,
    pub changes: Vec<FileChange>,
    /// Changes when the contents that are staged do.
    #[serde(default)]
    pub staged_contents: u64,
}

impl RepoStatus {
    pub fn is_clean(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn staged(&self) -> impl Iterator<Item = &FileChange> {
        self.changes.iter().filter(|change| change.staged.is_some() && !change.is_conflicted())
    }

    pub fn unstaged(&self) -> impl Iterator<Item = &FileChange> {
        self.changes.iter().filter(|change| change.unstaged.is_some() && !change.is_conflicted())
    }

    pub fn conflicted(&self) -> impl Iterator<Item = &FileChange> {
        self.changes.iter().filter(|change| change.is_conflicted())
    }
}

/// Parses `git status --porcelain=v2 --branch -z`.
pub(crate) fn parse_status(data: &[u8]) -> RepoStatus {
    let mut status = RepoStatus::default();
    let mut has_ahead_behind = false;
    let mut contents = DefaultHasher::new();
    let text = String::from_utf8_lossy(data);
    let mut records = text.split('\0').filter(|record| !record.is_empty());

    while let Some(record) = records.next() {
        let kinds = |code: &str| match code.as_bytes() {
            &[staged, unstaged] => (ChangeKind::from_code(staged), ChangeKind::from_code(unstaged)),
            _ => (None, None),
        };
        match record.as_bytes()[0] {
            b'#' => {
                parse_header(record, &mut status.head);
                has_ahead_behind |= record.starts_with("# branch.ab ");
            }
            // 1 XY sub mH mI mW hH hI path
            b'1' => {
                let fields: Vec<&str> = record.splitn(9, ' ').collect();
                if let &[_, code, _, _, mode, _, _, hash, path] = fields.as_slice() {
                    let (staged, unstaged) = kinds(code);
                    if staged.is_some() {
                        (path, mode, hash).hash(&mut contents);
                    }
                    status.changes.push(FileChange::new(path, staged, unstaged));
                }
            }
            // 2 XY sub mH mI mW hH hI Xscore path, followed by a record with the original path.
            b'2' => {
                let fields: Vec<&str> = record.splitn(10, ' ').collect();
                let original_path = records.next().map(str::to_owned);
                if let &[_, code, _, _, mode, _, _, hash, _, path] = fields.as_slice() {
                    let (staged, unstaged) = kinds(code);
                    if staged.is_some() {
                        (path, mode, hash).hash(&mut contents);
                    }
                    status.changes.push(FileChange { original_path, ..FileChange::new(path, staged, unstaged) });
                }
            }
            // u XY sub m1 m2 m3 mW h1 h2 h3 path
            b'u' => {
                let fields: Vec<&str> = record.splitn(11, ' ').collect();
                if let &[_, code, _, _, _, _, _, _, _, _, path] = fields.as_slice() {
                    let conflicted = Some(ChangeKind::Conflicted);
                    status.changes.push(FileChange {
                        conflict: ConflictKind::from_code(code),
                        ..FileChange::new(path, conflicted, conflicted)
                    });
                }
            }
            b'?' => {
                if let Some(path) = record.strip_prefix("? ") {
                    status.changes.push(FileChange::new(path, None, Some(ChangeKind::Untracked)));
                }
            }
            _ => {}
        }
    }
    status.staged_contents = contents.finish();
    // git leaves out `branch.ab` when the upstream's remote branch does not exist any more.
    status.head.upstream_gone = status.head.upstream.is_some() && !has_ahead_behind;
    status
}

fn parse_header(record: &str, head: &mut HeadState) {
    let mut parts = record.splitn(3, ' ').skip(1);
    let (Some(name), Some(value)) = (parts.next(), parts.next()) else { return };
    match name {
        "branch.oid" => head.commit = (value != "(initial)").then(|| value.to_owned()),
        "branch.head" => head.branch = (value != "(detached)").then(|| value.to_owned()),
        "branch.upstream" => head.upstream = Some(value.to_owned()),
        "branch.ab" => {
            for token in value.split(' ') {
                if let Some(count) = token.strip_prefix('+') {
                    head.ahead = count.parse().unwrap_or(0);
                } else if let Some(count) = token.strip_prefix('-') {
                    head.behind = count.parse().unwrap_or(0);
                }
            }
        }
        _ => {}
    }
}
