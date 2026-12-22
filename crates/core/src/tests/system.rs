use std::fs;
use std::path::{Path, PathBuf};

use super::support::*;
use crate::runner::{UTF8_CTYPE, child_environment};
use crate::ssh::{host_name, host_name_from_config, is_plain_host};
use crate::*;

fn environment(entries: &[(&str, &str)]) -> Environment {
    entries.iter().copied().collect()
}

#[test]
fn environment_for_git() {
    let child = child_environment(&environment(&[
        ("PATH", "/bin"),
        ("GIT_DIR", "/elsewhere"),
        ("GIT_INDEX_FILE", "/elsewhere/index"),
        ("GIT_LITERAL_PATHSPECS", "1"),
        ("LC_ALL", "es_ES.UTF-8"),
        ("LANGUAGE", "es"),
    ]));
    for name in ["GIT_DIR", "GIT_INDEX_FILE", "GIT_LITERAL_PATHSPECS", "LC_ALL", "LANGUAGE"] {
        assert!(!child.contains(name), "{name}");
    }
    assert_eq!(child.get_str("LC_CTYPE"), Some("es_ES.UTF-8"));
    assert_eq!(child.get_str("LC_MESSAGES"), Some("C"));
    assert_eq!(child.get_str("GIT_TERMINAL_PROMPT"), Some("0"));
    assert_eq!(child.get_str("PATH"), Some("/bin"));
    assert_eq!(child_environment(&environment(&[])).get_str("LC_CTYPE"), Some(UTF8_CTYPE));
    assert_eq!(child_environment(&environment(&[("LANG", "en_US.UTF-8")])).get("LC_CTYPE"), None);
}

/// Windows spells it `Path`, and there is only one.
#[test]
fn environment_names_follow_the_system() {
    let mut entries = environment(&[("Path", "a")]);
    assert_eq!(entries.contains("PATH"), cfg!(windows));
    entries.set("PATH", "b");
    assert_eq!(entries.iter().count(), if cfg!(windows) { 1 } else { 2 });
    assert_eq!(entries.get_str("PATH"), Some("b"));
}

/// The first `git` on the shell's `PATH` is used (Homebrew, MacPorts, Nix, Scoop); Apple's shim means the real one.
#[test]
fn git_from_the_path() {
    let folder = temporary_folder();
    let fake = folder.join("bin").join(format!("git{}", std::env::consts::EXE_SUFFIX));
    script(&fake, "exit 0");
    fs::create_dir_all(folder.join("empty").join(fake.file_name().unwrap())).unwrap();
    let search = |folders: &[&Path]| GitRunner::executable_on_path(Some(&std::env::join_paths(folders).unwrap()));
    assert_eq!(search(&[Path::new("relative"), &folder.join("empty"), &folder.join("bin")]), fake);
    assert_eq!(search(&[&folder.join("empty")]), GitRunner::default_executable());
    assert_eq!(GitRunner::executable_on_path(None), GitRunner::default_executable());
    #[cfg(target_os = "macos")]
    assert_eq!(search(&[Path::new("/usr/bin"), &folder.join("bin")]), GitRunner::default_executable());
}

#[test]
fn paths_are_normalized_without_the_disk() {
    let normalized = |path: &str| paths::normalize(Path::new(path));
    assert_eq!(normalized("/a/./b/../c/"), PathBuf::from("/a/c"));
    assert_eq!(normalized("/../a"), PathBuf::from("/a"));
    assert_eq!(normalized("../a/../../b"), PathBuf::from("../../b"));
    let folder = temporary_folder();
    assert!(!folder.to_str().unwrap().starts_with(r"\\?\"));
}

#[test]
fn persistable_keeps_toolchains_and_drops_secrets() {
    let kept = [("PATH", "/a"), ("LANG", "es_ES.UTF-8"), ("LC_CTYPE", "UTF-8"), ("NVM_DIR", "/n"), ("JAVA_HOME", "/j")];
    let mut all = environment(&kept);
    for name in [
        "GITHUB_TOKEN",
        "AWS_SECRET_ACCESS_KEY",
        "NPM_TOKEN",
        "OPENAI_API_KEY",
        "DB_PASSWORD",
        "TERM_SESSION_ID",
        "SSH_AUTH_SOCK",
        "RANDOM_VALUE",
    ] {
        all.set(name, "x");
    }
    assert_eq!(persistable(&all), environment(&kept));
}

// MARK: SSH

#[test]
fn host_name_from_ssh_config() {
    let output = "user git\nhostname github.com\nport 22\nhostkeyalias none\n";
    assert_eq!(host_name_from_config(output).as_deref(), Some("github.com"));
    assert_eq!(host_name_from_config("user git\n"), None);
    assert!(is_plain_host("github-work") && is_plain_host("git.example.com"));
    assert!(!is_plain_host("-oProxyCommand=x") && !is_plain_host("a b") && !is_plain_host(""));
}

/// The real `ssh -G` reads the configuration without connecting. On a busy machine it may not answer in time, but that
/// is not remembered: asking again works.
#[test]
fn host_name_with_the_real_ssh() {
    let name = (0..5).find_map(|_| host_name("github.com", &Environment::current()));
    assert_eq!(name.as_deref(), Some("github.com"));
    assert_eq!(host_name("-oProxyCommand=false", &Environment::current()), None);
}

// MARK: Login shell

#[cfg(unix)]
mod login_shell {
    use super::*;
    use crate::shell::{SCRIPT, arguments_for, fallback, load, parse};
    use std::time::{Duration, Instant};

    const LONG: Duration = Duration::from_secs(8);

    #[test]
    fn parses_between_markers() {
        let data = b"prompt noise__GITENEITOR_ENV_START__PATH=/a:/b\0HOME=/Users/x\0VAR=with=equals\0__GITENEITOR_ENV_END__more";
        let expected = environment(&[("PATH", "/a:/b"), ("HOME", "/Users/x"), ("VAR", "with=equals")]);
        assert_eq!(parse(data), Some(expected));
        assert_eq!(parse(b"no markers"), None);
        assert_eq!(parse(b"__GITENEITOR_ENV_START__PATH=/a\0"), None);
    }

    #[test]
    fn fallback_adds_package_managers_that_exist() {
        let existing = ["/usr/local/bin", "/home/x/.nix-profile/bin", "/usr/bin"].map(PathBuf::from);
        let base = environment(&[("PATH", "/usr/bin:/bin")]);
        let result = fallback(base, Path::new("/home/x"), |path| existing.iter().any(|folder| folder == path));
        assert_eq!(result.get_str("PATH"), Some("/usr/local/bin:/home/x/.nix-profile/bin:/usr/bin:/bin"));
    }

    /// csh and tcsh reject `-ilc`; the script runs in every POSIX-like shell, fish and csh.
    #[test]
    fn every_installed_shell_works() {
        assert_eq!(arguments_for(Path::new("/bin/zsh"))[0], "-ilc");
        assert_eq!(arguments_for(Path::new("/opt/homebrew/bin/fish"))[0], "-ilc");
        assert_eq!(arguments_for(Path::new("/bin/tcsh"))[0], "-ic");
        assert_eq!(arguments_for(Path::new("/usr/local/bin/nu"))[..3], ["-l", "-i", "-c"]);
        assert!(!SCRIPT.contains('\''));
        for shell in ["/bin/sh", "/bin/zsh", "/bin/bash", "/bin/tcsh", "/bin/csh", "/usr/bin/fish"].map(Path::new) {
            if shell.exists() {
                // A variable that only the shell's own environment has proves that the fallback was not used.
                let mut base = Environment::current();
                base.remove("SHLVL");
                base.set("GITENEITOR_TEST", "1");
                let loaded = load(shell, base.clone(), LONG);
                assert!(loaded.contains("PATH") && loaded.contains("HOME"), "{}", shell.display());
                assert!(loaded.contains("PWD") || loaded != base, "{}", shell.display());
            }
        }
        assert!(load_shell_environment().contains("PATH"));
    }

    /// A startup file that leaves a background job holding stdout must not delay the result.
    #[test]
    fn background_job_does_not_delay_loading() {
        let folder = temporary_folder();
        let shell = folder.join("fake-shell");
        script(&shell, "sleep 9 &\nprintf '__GITENEITOR_ENV_START__PATH=/fake\\000__GITENEITOR_ENV_END__'");
        let start = Instant::now();
        assert_eq!(load(&shell, Environment::current(), LONG).get_str("PATH"), Some("/fake"));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    /// A shell that hangs is stopped at the timeout and the fallback is used.
    #[test]
    fn hanging_shell_times_out() {
        let folder = temporary_folder();
        let shell = folder.join("hanging-shell");
        script(&shell, "sleep 9");
        let start = Instant::now();
        let base = environment(&[("PATH", "/usr/bin:/bin")]);
        let loaded = load(&shell, base, Duration::from_millis(300));
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(loaded.get_str("PATH").unwrap().ends_with("/usr/bin:/bin"));
    }
}

// MARK: Discovery

fn create(folder: &Path, paths: &[&str]) {
    for path in paths {
        fs::create_dir_all(folder.join(path)).unwrap();
    }
}

fn names(repos: &[DiscoveredRepo]) -> Vec<(String, Option<&str>)> {
    repos.iter().map(|repo| (repo.name(), repo.group.as_deref())).collect()
}

#[test]
fn finds_repositories_grouped_by_folder() {
    let root = temporary_folder();
    create(
        &root,
        &[
            "frontend/app-a/.git",
            "frontend/app-b/.git",
            "loose/.git",
            "frontend/app-a/node_modules/dep/.git",
            "other/nothing",
            "build/.git",
            "dist/inside/.git",
            "a/b/c/.git",
            "a/b/c/d/.git",
            "w/x/y/z/.git",
            ".hidden/x/.git",
        ],
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("frontend"), root.join("link")).unwrap();
    // `build` is a repository; `dist` is a skipped plain folder; `w/x/y/z` is too deep.
    let expected = [
        ("build".to_owned(), None),
        ("loose".to_owned(), None),
        ("c".to_owned(), Some("a/b")),
        ("app-a".to_owned(), Some("frontend")),
        ("app-b".to_owned(), Some("frontend")),
    ];
    assert_eq!(names(&scan(&root, 3)), expected);
}

#[test]
fn root_that_is_a_repository() {
    let root = temporary_folder();
    create(&root, &[".git", "sub/.git"]);
    assert_eq!(scan(&root, 3), [DiscoveredRepo { path: root.to_path_buf(), group: None, main: None }]);
}

/// With several roots, each root's repositories stay in their own groups, prefixed with the root's name.
#[test]
fn several_roots_keep_their_groups_apart() {
    let base = temporary_folder();
    create(
        &base,
        &[
            "work/Code/frontend/app/.git",
            "work/Code/loose/.git",
            "home/Code/frontend/site/.git",
            "Developer/tool/.git",
            "single/.git",
        ],
    );
    let roots = ["work/Code", "home/Code", "Developer", "single"].map(|path| base.join(path));
    let repos = scan_roots(&roots, 3);
    let group = |name: &str| repos.iter().find(|repo| repo.name() == name).unwrap().group.as_deref();
    assert_eq!(group("app"), Some("work/Code/frontend"));
    assert_eq!(group("loose"), Some("work/Code"));
    assert_eq!(group("site"), Some("home/Code/frontend"));
    assert_eq!(group("tool"), Some("Developer"));
    assert_eq!(group("single"), None);
    // One root: groups relative to it.
    assert_eq!(scan_roots(&roots[..1], 3), scan(&roots[0], 3));
    // The same root twice lists its repositories once.
    assert_eq!(scan_roots(&[roots[2].clone(), roots[2].clone()], 3).len(), 1);
}
