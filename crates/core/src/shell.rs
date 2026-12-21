//! The environment of the user's login shell.
//!
//! Apps opened from the desktop get a minimal `PATH`. Git hooks such as husky need `node` (nvm, Homebrew…), so the
//! shell's real environment is read once at launch, like VS Code does. On Windows there is nothing to read: apps
//! already get the user's whole environment.

use std::collections::BTreeSet;
#[cfg(unix)]
use std::{path::Path, time::Duration};

use crate::Environment;

/// How long the shell may take to start.
#[cfg(unix)]
const TIMEOUT: Duration = Duration::from_secs(8);

/// The environment of the user's login shell (`$SHELL`), or this process's plus the usual package managers' folders if
/// the shell fails or takes too long. It can take about a second: call it once, on a background thread.
pub fn load_shell_environment() -> Environment {
    let base = Environment::current();
    #[cfg(unix)]
    {
        let default = if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/sh" };
        let shell = base.get("SHELL").filter(|shell| !shell.is_empty()).unwrap_or(default.as_ref()).to_owned();
        load(Path::new(&shell), base, TIMEOUT)
    }
    #[cfg(not(unix))]
    base
}

#[cfg(unix)]
pub(crate) use unix::*;

#[cfg(unix)]
mod unix {
    use super::*;
    use crate::process::{ChildProcess, Limits};
    use crate::{CancelToken, paths};
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    const START_MARKER: &str = "__GITENEITOR_ENV_START__";
    const END_MARKER: &str = "__GITENEITOR_ENV_END__";

    /// Prints the environment between markers, which isolate it from whatever the startup files print. Valid in sh,
    /// bash, zsh, ksh, fish, csh and tcsh: no quotes, and `env` by its path so no alias or function replaces it.
    pub(crate) const SCRIPT: &str = "printf __GITENEITOR_ENV_START__; /usr/bin/env -0; printf __GITENEITOR_ENV_END__";

    /// Runs `shell` as an interactive login shell. Background jobs started by its startup files cannot delay it: the
    /// shell runs in its own process group, which is stopped on timeout, and lingering pipes are abandoned.
    pub(crate) fn load(shell: &Path, base: Environment, timeout: Duration) -> Environment {
        let arguments = arguments_for(shell);
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        let process = ChildProcess {
            executable: shell,
            arguments: &arguments,
            directory: &paths::home(),
            environment: &base,
            input: None,
        };
        // The exit code is not checked: a startup file may fail after `env` has run.
        process
            .run(Limits { timeout: Some(timeout), ..Default::default() }, &CancelToken::new())
            .ok()
            .and_then(|output| parse(&output.stdout))
            .filter(|environment| environment.contains("PATH"))
            .unwrap_or_else(|| fallback(base, &paths::home(), Path::exists))
    }

    /// Arguments for an interactive login shell that runs `SCRIPT`. csh and tcsh only accept `-l` alone, so they run
    /// as interactive shells (which read `.cshrc`/`.tcshrc`); nushell gets the script through `/bin/sh`.
    pub(crate) fn arguments_for(shell: &Path) -> Vec<String> {
        let arguments: &[&str] = match shell.file_name().and_then(OsStr::to_str) {
            Some("csh" | "tcsh") => &["-ic", SCRIPT],
            Some("nu") => {
                return ["-l", "-i", "-c"]
                    .map(str::to_owned)
                    .into_iter()
                    .chain([format!("^/bin/sh -c '{SCRIPT}'")])
                    .collect();
            }
            _ => &["-ilc", SCRIPT],
        };
        arguments.iter().map(|&argument| argument.to_owned()).collect()
    }

    pub(crate) fn parse(data: &[u8]) -> Option<Environment> {
        let find =
            |data: &[u8], marker: &str| data.windows(marker.len()).position(|window| window == marker.as_bytes());
        let start = find(data, START_MARKER)? + START_MARKER.len();
        let data = &data[start..];
        let data = &data[..find(data, END_MARKER)?];
        let environment: Environment = data
            .split(|&byte| byte == 0)
            .filter_map(|entry| {
                let equals = entry.iter().position(|&byte| byte == b'=')?;
                let name = std::str::from_utf8(&entry[..equals]).ok().filter(|name| !name.is_empty())?;
                Some((name, OsStr::from_bytes(&entry[equals + 1..])))
            })
            .collect();
        (!environment.is_empty()).then_some(environment)
    }

    /// Folders where package managers put their tools: Homebrew, MacPorts, Nix and Snap.
    const TOOL_FOLDERS: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/opt/local/bin",
            "~/.nix-profile/bin",
            "/nix/var/nix/profiles/default/bin",
            "/run/current-system/sw/bin",
        ]
    } else {
        &[
            "~/.local/bin",
            "/usr/local/bin",
            "/home/linuxbrew/.linuxbrew/bin",
            "~/.nix-profile/bin",
            "/nix/var/nix/profiles/default/bin",
            "/run/current-system/sw/bin",
            "/snap/bin",
        ]
    };

    /// If the shell fails, at least the usual package managers' folders that exist are added to `PATH`.
    pub(crate) fn fallback(mut base: Environment, home: &Path, exists: impl Fn(&Path) -> bool) -> Environment {
        let path = base.get("PATH").map_or_else(|| "/usr/bin:/bin:/usr/sbin:/sbin".into(), OsString::from);
        let current: Vec<PathBuf> = std::env::split_paths(&path).collect();
        let mut folders: Vec<PathBuf> = TOOL_FOLDERS
            .iter()
            .map(|folder| folder.strip_prefix("~/").map_or_else(|| folder.into(), |rest| home.join(rest)))
            .filter(|folder| exists(folder) && !current.contains(folder))
            .collect();
        folders.extend(current);
        if let Ok(path) = std::env::join_paths(folders) {
            base.set("PATH", path);
        }
        base
    }
}

/// The part of `environment` that is safe to store on disk to start faster next time: `PATH`, locale and toolchain
/// locations (`NVM_DIR`, `JAVA_HOME`, `PYENV_ROOT`…). Never anything that looks like a secret (`*TOKEN*`, `*SECRET*`,
/// `*KEY*`, `*PASSWORD*`…) and never session-specific values.
pub fn persistable(environment: &Environment) -> Environment {
    environment.iter().filter(|(name, _)| is_persistable(name)).collect()
}

fn is_persistable(name: &str) -> bool {
    const NAMES: [&str; 38] = [
        "PATH",
        "MANPATH",
        "INFOPATH",
        "LANG",
        "SHELL",
        "EDITOR",
        "VISUAL",
        "HOMEBREW_PREFIX",
        "HOMEBREW_CELLAR",
        "HOMEBREW_REPOSITORY",
        "NVM_BIN",
        "NVM_INC",
        "PNPM_HOME",
        "BUN_INSTALL",
        "DENO_INSTALL",
        "VOLTA_HOME",
        "FNM_DIR",
        "GOPATH",
        "GOROOT",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "JAVA_HOME",
        "ANDROID_HOME",
        "ANDROID_SDK_ROOT",
        "PYENV_ROOT",
        "RBENV_ROOT",
        "ASDF_DIR",
        "ASDF_DATA_DIR",
        "MISE_DATA_DIR",
        "SDKMAN_DIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "GNUPGHOME",
        "NIX_PATH",
        "NIX_PROFILES",
        "LOCALE_ARCHIVE",
    ];
    const SECRETS: [&str; 9] = ["TOKEN", "SECRET", "KEY", "PASS", "AUTH", "CREDENTIAL", "COOKIE", "SESSION", "PRIVATE"];

    let upper = name.to_uppercase();
    if SECRETS.iter().any(|marker| upper.contains(marker)) {
        return false;
    }
    let known: BTreeSet<&str> = NAMES.into();
    known.contains(name)
        || name.starts_with("LC_")
        || (["_HOME", "_ROOT", "_DIR"].iter().any(|end| name.ends_with(end)) && !name.starts_with("TMUX"))
}
