use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use crate::{linked_worktrees, paths};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DiscoveredRepo {
    pub path: PathBuf,
    /// Folder that groups it, relative to the root (`frontend`, `external`…). `None` if it hangs from the root (or is
    /// the root itself).
    pub group: Option<String>,
    /// The repository that it is a linked worktree of, if that one was found too.
    pub main: Option<PathBuf>,
}

impl DiscoveredRepo {
    pub fn name(&self) -> String {
        file_name(&self.path)
    }
}

/// Folders that are expensive to walk and never group repositories. A repository with one of these names is still
/// found; only the descent into a plain folder is skipped.
const SKIPPED_FOLDERS: [&str; 7] = ["node_modules", "Pods", "DerivedData", "build", "dist", "vendor", "target"];

/// macOS packages: folders the user sees as a file.
const PACKAGES: [&str; 5] = ["app", "bundle", "framework", "photoslibrary", "xcodeproj"];

/// Repositories under every root, each once, and right after each one its linked worktrees, wherever they are. With more than one root, groups start with the root folder's name
/// (`Developer`, `GitHub/frontend`) so that repositories of different roots never share a group; with a single root
/// they are relative to it, as in [`scan`]. A root that is itself a repository has no group.
pub fn scan_roots(roots: &[PathBuf], max_depth: usize) -> Vec<DiscoveredRepo> {
    let roots: Vec<PathBuf> = roots.iter().map(|root| paths::normalize(root)).collect();
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for (root, label) in roots.iter().zip(root_labels(&roots)) {
        for mut repo in scan(root, max_depth) {
            if !seen.insert(repo.path.clone()) {
                continue;
            }
            if roots.len() > 1 && repo.path != *root {
                repo.group = Some(match repo.group {
                    Some(group) => format!("{label}/{group}"),
                    None => label.clone(),
                });
            }
            found.push(repo);
        }
    }
    with_worktrees(found)
}

/// Agents keep their worktrees in hidden folders, inside the repository or in the user's: git knows where they are.
fn with_worktrees(found: Vec<DiscoveredRepo>) -> Vec<DiscoveredRepo> {
    let mut known: HashMap<PathBuf, PathBuf> =
        found.iter().map(|repo| (paths::real_path(&repo.path), repo.path.clone())).collect();
    let mut worktrees: HashMap<PathBuf, Vec<DiscoveredRepo>> = HashMap::new();
    let mut linked = HashSet::new();
    for repo in &found {
        for path in linked_worktrees(&repo.path) {
            // One that was also found by itself keeps the path that it was found with.
            let path = known.remove(&paths::real_path(&path)).unwrap_or(path);
            if linked.insert(path.clone()) {
                let worktree = DiscoveredRepo { path, group: repo.group.clone(), main: Some(repo.path.clone()) };
                worktrees.entry(repo.path.clone()).or_default().push(worktree);
            }
        }
    }
    let alone = found.into_iter().filter(|repo| !linked.contains(&repo.path));
    alone
        .flat_map(|repo| {
            let own = worktrees.remove(&repo.path).unwrap_or_default();
            std::iter::once(repo).chain(own)
        })
        .collect()
}

/// The name that prefixes each root's groups: its folder name, with as many parent folders as needed to tell apart
/// roots with the same name (`work/Code`, `personal/Code`).
fn root_labels(roots: &[PathBuf]) -> Vec<String> {
    let components: Vec<Vec<String>> = roots
        .iter()
        .map(|root| {
            let names = root.components().filter(|component| matches!(component, Component::Normal(_)));
            names.map(|name| name.as_os_str().to_string_lossy().into_owned()).collect()
        })
        .collect();
    let mut depth = vec![1; roots.len()];
    let label = |index: usize, depth: usize| {
        let names = &components[index];
        names[names.len().saturating_sub(depth)..].join("/")
    };
    // Each pass lengthens the labels that collide; it ends when all differ or none can grow.
    loop {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for (index, depth) in depth.iter().enumerate() {
            *counts.entry(label(index, *depth)).or_default() += 1;
        }
        let growable: Vec<usize> = (0..roots.len())
            .filter(|&index| counts[&label(index, depth[index])] > 1 && depth[index] < components[index].len())
            .collect();
        if growable.is_empty() {
            break;
        }
        for index in growable {
            depth[index] += 1;
        }
    }
    (0..roots.len())
        .map(|index| Some(label(index, depth[index])).filter(|label| !label.is_empty()))
        // The root of the disk (`/`, `C:\`) has no folder name.
        .zip(roots)
        .map(|(label, root)| label.unwrap_or_else(|| root.display().to_string()))
        .collect()
}

/// Repositories at most `max_depth` levels below `root`, sorted by group and name. If `root` is itself a repository, it
/// is the only result. Hidden folders, packages and symbolic links are not followed, so there are no loops.
pub fn scan(root: &Path, max_depth: usize) -> Vec<DiscoveredRepo> {
    let root = paths::normalize(root);
    if is_repository(&root) {
        return vec![DiscoveredRepo { path: root, group: None, main: None }];
    }
    let mut found = Vec::new();
    visit_children(&root, &mut Vec::new(), max_depth, &mut found);
    found.sort_by_cached_key(|repo| (repo.group.clone().unwrap_or_default(), repo.name().to_lowercase()));
    found
}

/// `.git` may be a folder or a file (linked worktrees and submodules).
fn is_repository(folder: &Path) -> bool {
    folder.join(".git").exists()
}

/// `parents` are the folders between the root (excluded) and `folder`'s children.
fn visit_children(folder: &Path, parents: &mut Vec<String>, max_depth: usize, found: &mut Vec<DiscoveredRepo>) {
    if parents.len() >= max_depth {
        return;
    }
    let Ok(children) = std::fs::read_dir(folder) else { return };
    for child in children.flatten() {
        // `file_type` does not follow symbolic links, nor junctions on Windows.
        if !child.file_type().is_ok_and(|kind| kind.is_dir()) || is_hidden(&child) {
            continue;
        }
        let path = child.path();
        let name = file_name(&path);
        if is_repository(&path) {
            let group = (!parents.is_empty()).then(|| parents.join("/"));
            found.push(DiscoveredRepo { path, group, main: None });
        } else if !SKIPPED_FOLDERS.contains(&name.as_str()) && !is_package(&path) {
            parents.push(name);
            visit_children(&path, parents, max_depth, found);
            parents.pop();
        }
    }
}

fn is_hidden(entry: &std::fs::DirEntry) -> bool {
    #[cfg(windows)]
    let marked = {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 0x2;
        entry.metadata().is_ok_and(|metadata| metadata.file_attributes() & HIDDEN != 0)
    };
    #[cfg(not(windows))]
    let marked = false;
    marked || entry.file_name().as_encoded_bytes().starts_with(b".")
}

fn is_package(path: &Path) -> bool {
    cfg!(target_os = "macos")
        && path.extension().is_some_and(|extension| PACKAGES.iter().any(|package| extension == *package))
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}
