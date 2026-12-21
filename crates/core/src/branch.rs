use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Branch {
    /// Full reference, e.g. `refs/heads/PROJ-898` or `refs/remotes/origin/devel`.
    pub reference: String,
    /// Short name: `PROJ-898` or `origin/devel`.
    pub name: String,
    pub commit: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// The upstream branch no longer exists.
    pub upstream_gone: bool,
    pub is_current: bool,
    /// Date of the last commit, in seconds since 1970.
    pub last_commit: Option<i64>,
    pub subject: String,
}

impl Branch {
    pub fn is_remote(&self) -> bool {
        self.reference.starts_with("refs/remotes/")
    }

    /// Remote it belongs to (`origin`), only for remote branches.
    pub fn remote(&self) -> Option<&str> {
        self.is_remote().then(|| self.name.split_once('/')).flatten().map(|(remote, _)| remote)
    }

    /// Name without the remote: `origin/devel` → `devel`.
    pub fn local_name(&self) -> &str {
        self.is_remote().then(|| self.name.split_once('/')).flatten().map_or(&self.name, |(_, name)| name)
    }
}

/// Branches that are not pushed to directly. Only used to flag them in the UI; the real protection is enforced by the
/// server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtectedBranches {
    pub names: BTreeSet<String>,
}

impl Default for ProtectedBranches {
    fn default() -> Self {
        Self { names: ["main", "master"].map(str::to_owned).into() }
    }
}

impl ProtectedBranches {
    /// Whether the branch (its name without the remote) is protected.
    pub fn contains(&self, local_name: &str) -> bool {
        self.names.contains(local_name)
    }
}

/// `git for-each-ref` format: NUL-separated fields, one record per line.
pub(crate) const FORMAT: &str = "--format=%(refname)%00%(refname:short)%00%(objectname:short)%00%(upstream:short)%00\
    %(upstream:track,nobracket)%00%(HEAD)%00%(committerdate:unix)%00%(contents:subject)";

/// Parses the output of `git for-each-ref` with `FORMAT`.
pub(crate) fn parse_branches(output: &str) -> Vec<Branch> {
    output
        .split('\n')
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\0').collect();
            let &[reference, name, commit, upstream, track, head, date, subject] = fields.as_slice() else {
                return None;
            };
            // refs/remotes/origin/HEAD is an alias, not a branch.
            if reference.starts_with("refs/remotes/") && reference.ends_with("/HEAD") {
                return None;
            }
            let (ahead, behind, upstream_gone) = parse_track(track);
            Some(Branch {
                reference: reference.to_owned(),
                name: name.to_owned(),
                commit: commit.to_owned(),
                upstream: (!upstream.is_empty()).then(|| upstream.to_owned()),
                ahead,
                behind,
                upstream_gone,
                is_current: head == "*",
                last_commit: date.parse().ok(),
                subject: subject.strip_suffix('\r').unwrap_or(subject).to_owned(),
            })
        })
        .collect()
}

/// Reads `ahead 2, behind 1`, `gone` or nothing.
fn parse_track(text: &str) -> (u32, u32, bool) {
    let (mut ahead, mut behind) = (0, 0);
    for part in text.split(',') {
        match part.trim().split_once(' ') {
            Some(("ahead", count)) => ahead = count.parse().unwrap_or(0),
            Some(("behind", count)) => behind = count.parse().unwrap_or(0),
            _ => {}
        }
    }
    (ahead, behind, text == "gone")
}
