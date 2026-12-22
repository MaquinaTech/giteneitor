//! Other programs of the user: `gh` and the agents' own commands.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::process::{ChildProcess, Limits};
use crate::runner::child_environment;
use crate::{CancelToken, Environment, paths};

/// The first program called `name` on the user's `PATH`.
pub fn find_program(name: &str, environment: &Environment) -> Option<PathBuf> {
    paths::find_executable(name, environment.get("PATH"))
}

/// The output of a program that runs in the user's home folder, never in a repository, whose configuration could
/// change what it does. `Err` has what it printed if it failed.
pub fn run_program(
    executable: &Path, arguments: &[&str], environment: &Environment, timeout: Duration,
) -> Result<String, String> {
    let process = ChildProcess {
        executable,
        arguments,
        directory: &paths::home(),
        environment: &child_environment(environment),
        input: None,
    };
    let limits = Limits { timeout: Some(timeout), ..Default::default() };
    let output = process.run(limits, &CancelToken::new()).map_err(|_| String::new())?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if output.exit_code == 0 { Ok(text(&output.stdout)) } else { Err(text(&output.stderr)) }
}
