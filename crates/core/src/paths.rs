use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

/// Removes `.` and `..` without touching the disk, so symbolic links are kept as written.
pub(crate) fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match result.components().next_back() {
                Some(Component::Normal(_)) => {
                    result.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => result.push(".."),
            },
            other => result.push(other),
        }
    }
    result
}

/// The text of one of git's own small files (`.git`, `commondir`, `HEAD`). `None` for anything else that has its name: a
/// pipe would wait forever and a device never ends.
pub(crate) fn read_small(file: &Path) -> Option<String> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    let metadata = std::fs::metadata(file).ok()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return None;
    }
    std::fs::read_to_string(file).ok()
}

/// Resolves an absolute or relative path against `base`, as git does in its `gitdir` and `commondir` files.
pub(crate) fn resolve(path: &str, base: &Path) -> PathBuf {
    normalize(&base.join(path))
}

/// The path with symbolic links resolved, or just normalized if it does not exist.
pub(crate) fn real_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).map(simplified).unwrap_or_else(|_| normalize(path))
}

/// `canonicalize` returns verbatim paths (`\\?\C:\…`) on Windows, which git and most programs do not accept.
#[cfg(windows)]
fn simplified(path: PathBuf) -> PathBuf {
    use std::path::Prefix;
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else { return path };
    let mut result = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:\\", drive as char)),
        Prefix::VerbatimUNC(server, share) => {
            let mut root = std::ffi::OsString::from(r"\\");
            root.push(server);
            root.push(r"\");
            root.push(share);
            root.push(r"\");
            PathBuf::from(root)
        }
        _ => return path,
    };
    result.extend(components.filter(|component| !matches!(component, Component::RootDir)));
    result
}

#[cfg(not(windows))]
fn simplified(path: PathBuf) -> PathBuf {
    path
}

/// The first executable called `name` on `path` (a `PATH` value), ignoring relative entries: the current folder,
/// which may be an untrusted repository, never decides what runs.
pub(crate) fn find_executable(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(path?)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(&file))
        .find(|candidate| is_executable(candidate))
}

pub(crate) fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

pub(crate) fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(std::env::temp_dir)
}
