use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use std::{fs, thread};

use crate::process::{ChildProcess, Limits, Output};
use crate::{CancelToken, Environment, GitRunner, Repository, RunOptions, paths};

/// A temporary folder that is deleted with its last clone.
#[derive(Clone)]
pub struct Folder(Arc<Inner>);

struct Inner(PathBuf);

impl Drop for Inner {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

impl std::ops::Deref for Folder {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0.0
    }
}

/// A new empty folder, with symbolic links resolved (the watcher reports real paths).
pub fn temporary_folder() -> Folder {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let name = format!("giteneitor-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let path = std::env::temp_dir().join(name);
    fs::remove_dir_all(&path).ok();
    fs::create_dir_all(&path).unwrap();
    Folder(Arc::new(Inner(paths::real_path(&path))))
}

/// Git as the tests run it: the developer's global and system configuration (hooks paths, `push.default`,
/// `pull.rebase`, signing, templates…) is ignored, so results do not depend on the machine.
pub static RUNNER: LazyLock<GitRunner> = LazyLock::new(|| {
    let config = std::env::temp_dir().join("giteneitor-empty-gitconfig");
    fs::write(&config, "").unwrap();
    let mut environment = Environment::current();
    environment.set("GIT_CONFIG_GLOBAL", config);
    environment.set("GIT_CONFIG_NOSYSTEM", "1");
    GitRunner::from_environment(environment)
});

/// A repository of the tests and the temporary folder it lives in.
#[derive(Clone)]
pub struct TestRepo {
    pub repo: Repository,
    pub base: Folder,
}

impl std::ops::Deref for TestRepo {
    type Target = Repository;
    fn deref(&self) -> &Repository {
        &self.repo
    }
}

impl TestRepo {
    /// Initialises a repository with an identity and no signing.
    pub fn init(base: &Folder, name: &str, branch: &str) -> Self {
        let path = base.join(name);
        fs::create_dir_all(&path).unwrap();
        RUNNER.run(&["init", "-q", "-b", branch], &path, RunOptions::default()).unwrap();
        let repo = Self { repo: Repository::new(path, RUNNER.clone()), base: base.clone() };
        repo.set_identity();
        repo
    }

    /// A repository on `devel` with one commit, pushed to a local bare remote (`origin`, in `remote.git`).
    pub fn with_remote() -> Self {
        let base = temporary_folder();
        let remote = base.join("remote.git");
        RUNNER.run(&["init", "-q", "--bare", "-b", "devel", text(&remote)], &base, RunOptions::default()).unwrap();
        let repo = Self::init(&base, "work", "devel");
        repo.run(&["remote", "add", "origin", text(&remote)]);
        repo.write("file.txt", "line 1\nline 2\n");
        repo.commit_all("chore: PROJ-1 initial");
        repo.push().unwrap();
        repo
    }

    /// A second clone of the remote, with an identity.
    pub fn clone_remote(&self, name: &str) -> Self {
        let path = self.base.join(name);
        let remote = self.base.join("remote.git");
        RUNNER.run(&["clone", "-q", text(&remote), text(&path)], &self.base, RunOptions::default()).unwrap();
        let clone = Self { repo: Repository::new(path, RUNNER.clone()), base: self.base.clone() };
        clone.set_identity();
        clone
    }

    fn set_identity(&self) {
        for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com"), ("commit.gpgsign", "false")] {
            self.run(&["config", key, value]);
        }
    }

    /// Runs git and returns its output.
    pub fn run(&self, arguments: &[&str]) -> String {
        RUNNER.run(arguments, self.path(), RunOptions::default()).unwrap().text()
    }

    pub fn run_in_remote(&self, arguments: &[&str]) -> String {
        RUNNER.run(arguments, &self.base.join("remote.git"), RunOptions::default()).unwrap().text()
    }

    pub fn write(&self, path: &str, text: &str) {
        write(&self.path().join(path), text);
    }

    pub fn read(&self, path: &str) -> String {
        fs::read_to_string(self.path().join(path)).unwrap()
    }

    pub fn exists(&self, path: &str) -> bool {
        self.path().join(path).exists()
    }

    pub fn commit_all(&self, message: &str) {
        self.stage_all().unwrap();
        self.commit(message).unwrap();
    }

    pub fn status(&self) -> crate::RepoStatus {
        self.repo.status(crate::UntrackedFiles::All).unwrap()
    }

    pub fn staged(&self) -> Vec<String> {
        self.status().staged().map(|change| change.path.clone()).collect()
    }
}

pub fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

pub fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Writes an executable script. A shell writes it, so this process never has it open for writing: a process that
/// another test starts at that moment would inherit it, and Linux refuses to run a file someone is writing.
pub fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let input = format!("#!/bin/sh\n{body}\n").into_bytes();
    let name = path.file_name().unwrap().to_str().unwrap();
    let command = format!("cat > '{name}' && chmod +x '{name}'");
    let output = shell_in(path.parent().unwrap(), &command, Some(input), Limits::default(), &CancelToken::new());
    assert_eq!(output.unwrap().exit_code, 0);
}

/// `/bin/sh`, or the one that comes with Git for Windows.
pub static SHELL: LazyLock<PathBuf> = LazyLock::new(|| {
    if !cfg!(windows) {
        return "/bin/sh".into();
    }
    let git = GitRunner::default_executable();
    git.parent().and_then(Path::parent).unwrap().join(r"bin\sh.exe")
});

pub fn shell_in(
    directory: &Path, command: &str, input: Option<Vec<u8>>, limits: Limits, cancel: &CancelToken,
) -> Result<Output, crate::process::Failure> {
    let process = ChildProcess {
        executable: &SHELL,
        arguments: &["-c", command],
        directory,
        environment: RUNNER.environment(),
        input,
    };
    process.run(limits, cancel)
}

/// A shell loop that keeps writing to `name`, to tell whether a process is still alive.
pub fn heartbeat(name: &str) -> String {
    format!("i=0; while [ $i -lt 100 ]; do echo x >> '{name}'; sleep 0.1; i=$((i+1)); done")
}

pub fn is_beating(file: &Path) -> bool {
    let size = || fs::metadata(file).map_or(0, |metadata| metadata.len());
    let before = size();
    thread::sleep(Duration::from_millis(1000));
    size() != before
}

/// Waits up to 10 s for `condition`.
pub fn wait_until(condition: impl Fn() -> bool) -> bool {
    for _ in 0..200 {
        if condition() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}
