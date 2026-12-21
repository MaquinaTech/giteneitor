use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use crate::process::{ChildProcess, Limits};
use crate::{CancelToken, Environment, paths};

const TIMEOUT: Duration = Duration::from_secs(2);

/// The real host name of an SSH host alias (`Host github-work` with `HostName github.com` in `~/.ssh/config`), or
/// `None` if it cannot be read.
///
/// Asks `ssh -G <alias>`, which only evaluates the configuration and never connects. Each alias is resolved once per
/// launch, unless `ssh` could not answer in time: then it is asked again the next time.
pub(crate) fn host_name(alias: &str, environment: &Environment) -> Option<String> {
    static CACHE: LazyLock<Mutex<HashMap<String, Option<String>>>> = LazyLock::new(Mutex::default);
    let cache = || CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(cached) = cache().get(alias) {
        return cached.clone();
    }
    let resolved = resolve(alias, environment).ok()?;
    cache().insert(alias.to_owned(), resolved.clone());
    resolved
}

/// `Err` if there is no answer: `ssh` did not run or did not finish.
fn resolve(alias: &str, environment: &Environment) -> Result<Option<String>, ()> {
    // A host name never starts with `-` and has no spaces: anything else could read as an option.
    if !is_plain_host(alias) {
        return Ok(None);
    }
    let Some(executable) = executable(environment) else { return Ok(None) };
    let process = ChildProcess {
        executable: &executable,
        arguments: &["-G", "--", alias],
        directory: &paths::home(),
        environment,
        input: None,
    };
    let limits = Limits { timeout: Some(TIMEOUT), ..Default::default() };
    let output = process.run(limits, &CancelToken::new()).map_err(|_| ())?;
    if output.exit_code != 0 {
        return Ok(None);
    }
    Ok(host_name_from_config(&String::from_utf8_lossy(&output.stdout)))
}

fn executable(environment: &Environment) -> Option<PathBuf> {
    paths::find_executable("ssh", environment.get("PATH")).or_else(|| {
        let usual = if cfg!(windows) { r"C:\Windows\System32\OpenSSH\ssh.exe" } else { "/usr/bin/ssh" };
        Some(PathBuf::from(usual)).filter(|path| paths::is_executable(path))
    })
}

pub(crate) fn is_plain_host(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && host.chars().all(|character| character.is_alphanumeric() || "._-".contains(character))
}

/// The value of the `hostname` line of `ssh -G` output.
pub(crate) fn host_name_from_config(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let (name, value) = line.split_once(' ')?;
        (name.eq_ignore_ascii_case("hostname") && !value.trim().is_empty()).then(|| value.trim().to_owned())
    })
}
