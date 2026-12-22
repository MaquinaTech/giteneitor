use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::process::{ChildProcess, Failure, Limits};
use crate::{CancelToken, Environment, GitError, paths};

/// Raw result of a git command.
#[derive(Clone, Debug)]
pub struct GitOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
    /// `stdout` was cut at the requested `max_output_bytes` and git was stopped.
    pub truncated: bool,
}

impl GitOutput {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// The text without surrounding whitespace.
    pub fn trimmed(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim().to_owned()
    }

    pub fn success(&self) -> bool {
        self.exit_code == 0
    }
}

/// How to run a git command.
#[derive(Clone, Default)]
pub struct RunOptions<'a> {
    /// Global git options (`-c key=value`, `--literal-pathspecs`) placed before the command. They are left out of
    /// `GitError::arguments`, so messages name the command itself.
    pub globals: &'a [&'a str],
    /// Data for the command's standard input.
    pub input: Option<Vec<u8>>,
    /// Return the output of a command that fails instead of an error.
    pub allow_failure: bool,
    /// Fail instead of downloading what a partial clone lacks, which runs the ssh command of its configuration.
    pub offline: bool,
    /// Limit for the total time.
    pub timeout: Option<Duration>,
    /// Limit for the time without any output.
    pub idle_timeout: Option<Duration>,
    /// Reading stops at this size, git is stopped and the output is marked `truncated` (never an error).
    pub max_output_bytes: Option<usize>,
    /// Another index instead of the repository's own.
    pub index: Option<&'a Path>,
    pub cancel: CancelToken,
}

/// Runs `git` as a subprocess (see [`GitRunner::executable_on_path`] for which one).
///
/// Uses the user's environment (SSH keys, `~/.gitconfig`, `PATH` for hooks such as husky) and forces a
/// non-interactive mode so no command ever waits for a password.
#[derive(Clone, Debug)]
pub struct GitRunner {
    executable: PathBuf,
    environment: Arc<Environment>,
    /// `environment` as git gets it.
    child_environment: Arc<Environment>,
    /// The same, for commands that must not download anything.
    offline_environment: Arc<Environment>,
}

impl Default for GitRunner {
    /// The first git on this process's `PATH`, with its environment.
    fn default() -> Self {
        Self::from_environment(Environment::current())
    }
}

impl GitRunner {
    pub fn new(executable: PathBuf, environment: Environment) -> Self {
        let child_environment = child_environment(&environment);
        let mut offline_environment = child_environment.clone();
        offline_environment.set("GIT_NO_LAZY_FETCH", "1");
        // For git older than 2.45, which does not know the variable above: no protocol is allowed.
        offline_environment.set("GIT_ALLOW_PROTOCOL", "none");
        Self {
            executable,
            environment: Arc::new(environment),
            child_environment: Arc::new(child_environment),
            offline_environment: Arc::new(offline_environment),
        }
    }

    /// The git that `environment` (e.g. the user's shell environment) finds.
    pub fn from_environment(environment: Environment) -> Self {
        Self::new(Self::executable_on_path(environment.get("PATH")), environment)
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    /// Runs `git <arguments>` in `directory`. An exit code other than 0 is an error, unless `allow_failure` is set.
    pub fn run(&self, arguments: &[&str], directory: &Path, options: RunOptions) -> Result<GitOutput, GitError> {
        let all: Vec<&str> = BASE_ARGUMENTS.iter().chain(options.globals).chain(arguments).copied().collect();
        let mut environment = if options.offline { &self.offline_environment } else { &self.child_environment };
        let with_index = options.index.map(|index| {
            let mut environment = Environment::clone(environment);
            environment.set("GIT_INDEX_FILE", index);
            Arc::new(environment)
        });
        if let Some(with_index) = &with_index {
            environment = with_index;
        }
        let process = ChildProcess {
            executable: &self.executable,
            arguments: &all,
            directory,
            environment,
            input: options.input,
        };
        let limits = Limits {
            timeout: options.timeout,
            idle_timeout: options.idle_timeout,
            max_output_bytes: options.max_output_bytes,
        };
        let raw = process.run(limits, &options.cancel).map_err(|failure| match failure {
            // Which limit fired: the idle one unless a shorter total limit was also set.
            Failure::TimedOut => GitError::timed_out(
                arguments,
                options.idle_timeout.filter(|idle| options.timeout.is_none_or(|timeout| *idle < timeout)),
            ),
            Failure::Cancelled => GitError::cancelled(arguments),
            Failure::Launch(message) => GitError::new(arguments, -1, message),
        })?;
        let output = GitOutput {
            exit_code: raw.exit_code,
            stdout: raw.stdout,
            stderr: String::from_utf8_lossy(&raw.stderr).into_owned(),
            truncated: raw.truncated,
        };
        if output.exit_code != 0 && !options.allow_failure && !output.truncated {
            // Some errors (e.g. "nothing to commit") are printed on stdout.
            let text = output.text();
            let message: Vec<&str> =
                [output.stderr.as_str(), &text].into_iter().filter(|part| !part.is_empty()).collect();
            return Err(GitError::new(arguments, output.exit_code, message.join("\n")));
        }
        Ok(output)
    }

    /// The `git` the user gets in a terminal: the first one on `path` (the login shell's `PATH`, so Homebrew,
    /// MacPorts, Nix or Scoop installs win). Apple's `/usr/bin/git` shim, or no `git` on `path`, mean
    /// [`GitRunner::default_executable`].
    pub fn executable_on_path(path: Option<&OsStr>) -> PathBuf {
        match paths::find_executable("git", path) {
            Some(found) if !(cfg!(target_os = "macos") && found == Path::new("/usr/bin/git")) => found,
            _ => Self::default_executable(),
        }
    }

    /// Where git usually is when it is not on the `PATH`.
    pub fn default_executable() -> PathBuf {
        static EXECUTABLE: OnceLock<PathBuf> = OnceLock::new();
        EXECUTABLE.get_or_init(find_default_executable).clone()
    }
}

/// The real `git` from the Command Line Tools or Xcode. `/usr/bin/git` is a shim that runs `xcrun` to find it: one
/// extra process per call.
#[cfg(target_os = "macos")]
fn find_default_executable() -> PathBuf {
    let developer_folders = [
        std::env::var_os("DEVELOPER_DIR").map(PathBuf::from),
        // Whatever `xcode-select` chose.
        std::fs::read_link("/var/db/xcode_select_link").ok(),
        Some("/Library/Developer/CommandLineTools".into()),
    ];
    developer_folders
        .into_iter()
        .flatten()
        .map(|folder| folder.join("usr/bin/git"))
        .find(|candidate| paths::is_executable(candidate))
        .unwrap_or_else(|| "/usr/bin/git".into())
}

/// Git for Windows, installed for everyone or only for the user.
#[cfg(windows)]
fn find_default_executable() -> PathBuf {
    let folder = |variable: &str, rest: &str| std::env::var_os(variable).map(|base| PathBuf::from(base).join(rest));
    [
        folder("ProgramFiles", r"Git\cmd\git.exe"),
        folder("ProgramW6432", r"Git\cmd\git.exe"),
        folder("LOCALAPPDATA", r"Programs\Git\cmd\git.exe"),
    ]
    .into_iter()
    .flatten()
    .find(|candidate| paths::is_executable(candidate))
    .unwrap_or_else(|| r"C:\Program Files\Git\cmd\git.exe".into())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn find_default_executable() -> PathBuf {
    "/usr/bin/git".into()
}

/// Common options: unescaped paths, no colour, no pager.
const BASE_ARGUMENTS: [&str; 5] = ["-c", "core.quotePath=false", "-c", "color.ui=false", "--no-pager"];

const OVERRIDES: [(&str, &str); 7] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_EDITOR", "true"),
    ("GIT_SEQUENCE_EDITOR", "true"),
    ("GIT_MERGE_AUTOEDIT", "no"),
    ("SSH_ASKPASS_REQUIRE", "never"),
    // English messages for `ErrorKind::classify`, without forcing the C locale on hooks.
    ("LC_MESSAGES", "C"),
];

/// Variables that would point git at another repository, index or pathspec mode. They are set, for example, when the
/// app or the tests are started from inside a git hook.
const SCRUBBED: [&str; 18] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_INTERNAL_SUPER_PREFIX",
    "GIT_QUARANTINE_PATH",
    "GIT_CONFIG_PARAMETERS",
    "GIT_LITERAL_PATHSPECS",
    "GIT_GLOB_PATHSPECS",
    "GIT_NOGLOB_PATHSPECS",
    "GIT_ICASE_PATHSPECS",
    "GIT_NO_LAZY_FETCH",
    "GIT_PAGER",
    "LANGUAGE",
];

/// A UTF-8 character set without choosing a language. macOS accepts the bare name; elsewhere it is not a locale.
pub(crate) const UTF8_CTYPE: &str = if cfg!(target_os = "macos") { "UTF-8" } else { "C.UTF-8" };

/// The environment git runs with: the user's, minus repository overrides, plus `OVERRIDES`.
pub(crate) fn child_environment(base: &Environment) -> Environment {
    let mut environment = base.clone();
    for name in SCRUBBED {
        environment.remove(name);
    }
    // `LC_ALL` would override `LC_MESSAGES`. Its character set is kept for hooks via `LC_CTYPE`.
    let all = environment.remove("LC_ALL").filter(|value| !value.is_empty());
    if !environment.contains("LC_CTYPE") {
        if let Some(all) = all {
            environment.set("LC_CTYPE", all);
        } else if !environment.contains("LANG") {
            environment.set("LC_CTYPE", UTF8_CTYPE);
        }
    }
    for (name, value) in OVERRIDES {
        environment.set(name, value);
    }
    environment
}
