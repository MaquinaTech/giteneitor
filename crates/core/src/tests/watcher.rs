use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use notify::Event;
use notify::event::{CreateKind, EventKind, Flag};

use super::support::*;
use crate::watcher::{Changes, RepoWatcher, Scope};

/// A running watcher and every group of changes it delivered.
struct Watched {
    watcher: RepoWatcher,
    log: Arc<Mutex<Vec<Changes>>>,
}

impl Watched {
    fn new(repos: &[&Path], ignored: &[(&Path, &[&str])]) -> Self {
        let log = Arc::new(Mutex::new(Vec::new()));
        let repos: Vec<PathBuf> = repos.iter().map(|repo| repo.to_path_buf()).collect();
        let ignored: HashMap<PathBuf, Vec<String>> =
            ignored.iter().map(|(repo, paths)| (repo.to_path_buf(), strings(paths))).collect();
        let sink = log.clone();
        let handler = move |changes| sink.lock().unwrap().push(changes);
        let watcher = RepoWatcher::start(&repos, &ignored, Duration::from_millis(50), handler).unwrap();
        Self { watcher, log }
    }

    /// Everything reported because of `action`, once `done` or after 10 s. First waits until events from the test's own
    /// setup have stopped arriving: the system can deliver them late on a loaded machine.
    fn after(&self, action: impl FnOnce(), done: impl Fn(&Changes) -> bool) -> Changes {
        self.settle();
        self.log.lock().unwrap().clear();
        action();
        let merged = || {
            self.log.lock().unwrap().iter().fold(Changes::default(), |mut all, changes| {
                all.repos.extend(changes.repos.iter().cloned());
                all.working_tree.extend(changes.working_tree.iter().cloned());
                all.rescan.extend(changes.rescan.iter().cloned());
                for (repo, folders) in &changes.folders {
                    all.folders.entry(repo.clone()).or_default().extend(folders.iter().cloned());
                }
                all
            })
        };
        wait_until(|| done(&merged()));
        merged()
    }

    fn settle(&self) {
        let count = || self.log.lock().unwrap().len();
        for _ in 0..10 {
            let before = count();
            thread::sleep(Duration::from_millis(400));
            if count() == before {
                return;
            }
        }
    }
}

fn strings(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|&text| text.to_owned()).collect()
}

fn set<T: Eq + std::hash::Hash>(items: impl IntoIterator<Item = T>) -> HashSet<T> {
    items.into_iter().collect()
}

#[test]
fn reports_the_changed_repository() {
    let root = temporary_folder();
    let (a, b) = (root.join("a"), root.join("b"));
    fs::create_dir_all(a.join("src")).unwrap();
    fs::create_dir_all(&b).unwrap();
    let watched = Watched::new(&[&a, &b], &[]);
    let changes = watched.after(|| write(&a.join("src/f.txt"), "x"), |changes| !changes.repos.is_empty());
    assert_eq!(changes.repos, set([a.clone()]));
    assert_eq!(changes.working_tree, set([a.clone()]));
    assert!(changes.folders[&a].contains("src"), "{:?}", changes.folders);
    assert!(changes.rescan.is_empty());
}

#[test]
fn separates_changes_inside_the_git_folder() {
    let repo = temporary_folder();
    fs::create_dir_all(repo.join(".git/refs")).unwrap();
    let watched = Watched::new(&[&repo], &[]);
    let changes = watched.after(|| write(&repo.join(".git/refs/HEAD2"), "x"), |changes| !changes.repos.is_empty());
    assert_eq!(changes.repos, set([repo.to_path_buf()]));
    assert!(changes.working_tree.is_empty(), "{changes:?}");
}

/// A commit in a linked worktree only touches the main repository's `.git`: it is reported for the worktree.
#[test]
fn follows_git_folders_outside_the_worktree() {
    let main = TestRepo::with_remote();
    let worktree = main.base.join("wt");
    main.run(&["worktree", "add", "-q", "-b", "PROJ-70", text(&worktree)]);
    assert_eq!(Scope::new(std::slice::from_ref(&worktree)).top_folders().len(), 2);
    let watched = Watched::new(&[&worktree], &[]);
    let head = main.path().join(".git/worktrees/wt/HEAD");
    let changes = watched.after(|| write(&head, "ref: refs/heads/other\n"), |changes| !changes.repos.is_empty());
    assert_eq!(changes.repos, set([worktree]));
    assert!(changes.working_tree.is_empty(), "{changes:?}");
}

/// A `status`, which reads everything, must not look like a change: the app would refresh forever.
#[test]
fn reading_is_not_a_change() {
    let repo = TestRepo::with_remote();
    repo.write("new/untracked.txt", "x\n");
    let watched = Watched::new(&[repo.path()], &[]);
    let read = || {
        repo.status();
        repo.branches().unwrap();
        repo.ignored_directories().unwrap();
        thread::sleep(Duration::from_millis(500));
    };
    let changes = watched.after(read, |_| true);
    assert_eq!(changes, Changes::default());
}

/// Folders created while watching are followed, also when they arrive with content or are renamed.
#[test]
fn follows_new_folders() {
    let repo = temporary_folder();
    fs::create_dir_all(repo.join(".git")).unwrap();
    let outside = temporary_folder();
    write(&outside.join("deep/er/f.txt"), "x");
    let watched = Watched::new(&[&repo], &[]);
    let key = repo.to_path_buf();
    let has = |changes: &Changes, folder: &str| changes.folders.get(&key).is_some_and(|all| all.contains(folder));

    let changes = watched.after(|| fs::rename(outside.join("deep"), repo.join("one")).unwrap(), |c| has(c, ""));
    assert!(has(&changes, ""), "{changes:?}");
    let changes = watched.after(|| write(&repo.join("one/er/g.txt"), "x"), |c| has(c, "one/er"));
    assert!(has(&changes, "one/er"), "{changes:?}");
    watched.after(|| fs::rename(repo.join("one"), repo.join("two")).unwrap(), |c| has(c, ""));
    let changes = watched.after(|| write(&repo.join("two/er/h.txt"), "x"), |c| has(c, "two/er"));
    assert!(has(&changes, "two/er") && !has(&changes, "one/er"), "{changes:?}");
}

#[test]
fn ignored_folders_are_not_reported_until_they_are_not_ignored() {
    let repo = temporary_folder();
    for folder in [".git/objects", "dist/assets", "node_modules/a", "src"] {
        fs::create_dir_all(repo.join(folder)).unwrap();
    }
    let key = repo.to_path_buf();
    let watched = Watched::new(&[&repo], &[(&key, &["dist/"])]);
    let write_all = || {
        for path in ["dist/assets/a.js", "node_modules/a/b.js", ".git/objects/x", "src/last.txt"] {
            write(&repo.join(path), "x");
        }
    };
    let changes = watched.after(write_all, |changes| changes.folders.contains_key(&key));
    assert_eq!(changes.folders[&key], set(["src".to_owned()]));

    watched.watcher.set_ignored_directories(&key, &strings(&["src"]));
    let changes = watched.after(
        || {
            write(&repo.join("src/ignored.txt"), "x");
            write(&repo.join("dist/assets/b.js"), "x");
        },
        |changes| changes.folders.contains_key(&key),
    );
    assert_eq!(changes.folders[&key], set(["dist/assets".to_owned()]));
    assert!(watched.watcher.incomplete().is_empty());
}

/// Dropping the watcher from its own handler must not block.
#[test]
fn can_be_dropped_from_its_handler() {
    let repo = temporary_folder();
    let slot: Arc<Mutex<Option<RepoWatcher>>> = Arc::default();
    let inside = slot.clone();
    let handler = move |_| drop(inside.lock().unwrap().take());
    let watcher =
        RepoWatcher::start(&[repo.to_path_buf()], &HashMap::new(), Duration::from_millis(20), handler).unwrap();
    *slot.lock().unwrap() = Some(watcher);
    thread::sleep(Duration::from_millis(300));
    write(&repo.join("x"), "x");
    assert!(wait_until(|| slot.try_lock().is_ok_and(|slot| slot.is_none())));
}

#[test]
fn classifies_events() {
    let root = temporary_folder();
    let (a, b) = (root.join("a"), root.join("b"));
    let mut scope = Scope::new(&[a.clone(), b.clone()]);
    scope.set_ignored(&a, &strings(&["dist/", ".next"]));
    let changes = |paths: &[PathBuf]| {
        let mut changes = Changes::default();
        for path in paths {
            scope.add(&Event::new(EventKind::Create(CreateKind::Any)).add_path(path.clone()), &mut changes);
        }
        changes
    };
    let ignored = [
        "a/dist",
        "a/dist/assets/x.js",
        "a/.next/x",
        "a/x/node_modules/y/z.js",
        "a/.git/objects/ab/cd",
        "a/.git/logs/HEAD",
        "a/.git/modules/sub/objects/ab",
        "elsewhere/x",
    ];
    assert_eq!(changes(&ignored.map(|path| root.join(path))), Changes::default());

    let found = changes(&["a/distribution/x", "a/README.md", "a/.git/index"].map(|path| root.join(path)));
    assert_eq!((&found.repos, &found.working_tree), (&set([a.clone()]), &set([a.clone()])));
    assert_eq!(found.folders[&a], set(["distribution".to_owned(), String::new()]));
    // A branch whose name looks like an ignored folder.
    assert_eq!(changes(&[root.join("a/.git/refs/heads/objects/x")]).repos, set([a.clone()]));

    let rescan = Event::new(EventKind::Other).set_flag(Flag::Rescan);
    for (event, expected) in [
        (rescan.clone(), set([a.clone(), b.clone()])),
        (rescan.clone().add_path(root.to_path_buf()), set([a.clone(), b.clone()])),
        (rescan.add_path(a.join("src")), set([a.clone()])),
    ] {
        let mut changes = Changes::default();
        scope.add(&event, &mut changes);
        assert!(changes.rescan == expected && changes.working_tree == expected && changes.repos == expected);
    }
}

/// `.git` may be a file that points anywhere: only a git folder is watched.
#[test]
fn does_not_watch_what_is_not_a_git_folder() {
    let root = temporary_folder();
    let (repo, other) = (root.join("repo"), root.join("other"));
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&other).unwrap();
    write(&repo.join(".git"), &format!("gitdir: {}\n", other.display()));
    let repos = [repo];
    assert_eq!(Scope::new(&repos).top_folders().len(), 1);
    write(&other.join("HEAD"), "ref: refs/heads/main\n");
    assert_eq!(Scope::new(&repos).top_folders().len(), 1);
    fs::create_dir_all(other.join("objects")).unwrap();
    assert_eq!(Scope::new(&repos).top_folders().len(), 2);
}
