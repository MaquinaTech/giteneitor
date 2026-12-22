use std::thread;
use std::time::{Duration, Instant};

use super::support::*;
use crate::process::{ChildProcess, Failure, Limits, Output};
use crate::*;

fn sh_with(command: &str, input: Option<Vec<u8>>, limits: Limits) -> Result<Output, Failure> {
    shell_in(&std::env::temp_dir(), command, input, limits, &CancelToken::new())
}

fn sh(command: &str) -> Output {
    sh_with(command, None, Limits::default()).unwrap()
}

fn milliseconds(count: u64) -> Option<Duration> {
    Some(Duration::from_millis(count))
}

#[test]
fn timeout_stops_the_process() {
    let start = Instant::now();
    let limits = Limits { timeout: milliseconds(300), ..Default::default() };
    assert_eq!(sh_with("sleep 8", None, limits).unwrap_err(), Failure::TimedOut);
    assert!(start.elapsed() < Duration::from_secs(4));
}

#[test]
fn idle_timeout_only_fires_without_output() {
    let limits = Limits { idle_timeout: milliseconds(300), ..Default::default() };
    assert_eq!(sh_with("sleep 8", None, limits).unwrap_err(), Failure::TimedOut);
    // Runs for longer than the limit in total, but is never silent for that long. The margin is wide because starting
    // `sleep` can stall on a loaded machine.
    let limits = Limits { idle_timeout: milliseconds(1500), ..Default::default() };
    let output = sh_with("i=0; while [ $i -lt 20 ]; do echo x; sleep 0.1; i=$((i+1)); done", None, limits).unwrap();
    assert!(output.exit_code == 0 && output.stdout.len() == 40);
}

/// Cancelling stops everything the process started, including children that keep the pipes open.
#[test]
fn cancellation_stops_descendants() {
    let folder = temporary_folder();
    let (child, own) = (folder.join("child"), folder.join("own"));
    let cancel = CancelToken::new();
    let command = format!("({}) & {}", heartbeat("child"), heartbeat("own"));
    let elapsed = thread::scope(|scope| {
        let run = scope.spawn(|| shell_in(&folder, &command, None, Limits::default(), &cancel));
        assert!(wait_until(|| child.exists() && own.exists()));
        let start = Instant::now();
        cancel.cancel();
        assert_eq!(run.join().unwrap().unwrap_err(), Failure::Cancelled);
        start.elapsed()
    });
    assert!(elapsed < Duration::from_secs(4), "{elapsed:?}");
    assert!(!is_beating(&child) && !is_beating(&own));
}

/// A process that ignores the first signal is killed.
#[cfg(unix)]
#[test]
fn stubborn_processes_are_killed() {
    let folder = temporary_folder();
    let start = Instant::now();
    let limits = Limits { timeout: milliseconds(300), ..Default::default() };
    let command = format!("trap '' TERM; {}", heartbeat("beat"));
    assert_eq!(shell_in(&folder, &command, None, limits, &CancelToken::new()).unwrap_err(), Failure::TimedOut);
    assert!((2..5).contains(&start.elapsed().as_secs()));
    assert!(!is_beating(&folder.join("beat")));
}

#[test]
fn cancelled_before_start_does_not_run() {
    let folder = temporary_folder();
    let cancel = CancelToken::new();
    cancel.cancel();
    let result = shell_in(&folder, "echo ran > ran", None, Limits::default(), &cancel);
    assert_eq!(result.unwrap_err(), Failure::Cancelled);
    assert!(!folder.join("ran").exists());
}

/// Once the child exits, a descendant holding the pipes delays the result at most the drain grace, and is left alone.
#[test]
fn lingering_descendant_does_not_block() {
    let folder = temporary_folder();
    let start = Instant::now();
    let command = format!("({}) & echo done", heartbeat("beat"));
    let output = shell_in(&folder, &command, None, Limits::default(), &CancelToken::new()).unwrap();
    assert!(start.elapsed() < Duration::from_secs(6), "{:?}", start.elapsed());
    assert_eq!(output.stdout, b"done\n");
    assert!(is_beating(&folder.join("beat")));
}

#[test]
fn many_concurrent_processes_all_finish() {
    let codes: Vec<i32> = thread::scope(|scope| {
        let command = |index| if index % 2 == 0 { "exit 3" } else { "sleep 0.1; echo x" };
        let runs: Vec<_> = (0..40).map(|index| scope.spawn(move || sh(command(index)).exit_code)).collect();
        runs.into_iter().map(|run| run.join().unwrap()).collect()
    });
    assert_eq!(codes.iter().filter(|&&code| code == 3).count(), 20);
    assert_eq!(codes.iter().filter(|&&code| code == 0).count(), 20);
}

#[test]
fn reads_large_output_on_both_pipes() {
    let output = sh("head -c 300000 /dev/zero; head -c 200000 /dev/zero >&2");
    assert_eq!((output.stdout.len(), output.stderr.len()), (300_000, 200_000));
}

#[test]
fn output_limit_truncates_and_stops() {
    let start = Instant::now();
    let limits = Limits { max_output_bytes: Some(1000), ..Default::default() };
    let output = sh_with("yes 0123456789", None, limits).unwrap();
    assert!(start.elapsed() < Duration::from_secs(4));
    assert!(output.truncated && output.stdout.len() == 1000);
}

#[test]
fn writes_input_and_survives_closed_stdin() {
    let input = vec![b'A'; 200_000];
    assert_eq!(sh_with("cat", Some(input.clone()), Limits::default()).unwrap().stdout, input);
    // The child exits without reading.
    assert_eq!(sh_with("exit 0", Some(vec![b'A'; 1_000_000]), Limits::default()).unwrap().exit_code, 0);
}

/// Neither ssh nor a hook can ask for anything in the terminal the app was started from.
#[cfg(unix)]
#[test]
fn child_has_no_terminal_and_leads_its_group() {
    assert_eq!(sh("(: < /dev/tty) 2> /dev/null && echo terminal; true").stdout, b"");
    let output = sh("echo $$ $(ps -o pgid= -p $$)");
    let text = String::from_utf8(output.stdout).unwrap();
    let fields: Vec<&str> = text.split_whitespace().collect();
    assert!(fields.len() == 2 && fields[0] == fields[1], "{fields:?}");
}

#[test]
fn reports_exit_codes_and_launch_failures() {
    assert_eq!(sh("exit 3").exit_code, 3);
    let missing = std::env::temp_dir().join("giteneitor-nonexistent");
    let error = RUNNER.run(&["status"], &missing, RunOptions::default()).unwrap_err();
    assert!(error.stderr.contains("giteneitor-nonexistent"));
    let process = ChildProcess {
        executable: &missing,
        arguments: &[],
        directory: &std::env::temp_dir(),
        environment: &Environment::new(),
        input: None,
    };
    assert!(matches!(process.run(Limits::default(), &CancelToken::new()), Err(Failure::Launch(_))));
}

#[test]
fn git_timeout_stops_hooks() {
    let base = temporary_folder();
    let repo = TestRepo::init(&base, "repo", "main");
    script(&repo.path().join(".git/hooks/pre-commit"), &format!("({}) & {}", heartbeat("beat"), heartbeat("beat")));
    repo.write("x.txt", "x\n");
    repo.stage(&["x.txt"]).unwrap();
    let start = Instant::now();
    let options = RunOptions { timeout: Some(Duration::from_secs(1)), ..Default::default() };
    let error = RUNNER.run(&["commit", "-m", "x"], repo.path(), options).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Timeout);
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(repo.exists("beat") && !is_beating(&repo.path().join("beat")));
}

/// A commit that is stopped must not leave `index.lock` behind: every later command would fail.
///
/// On Windows this needs what a desktop app has: no console. It gives up the test process's own, so it runs alone (see
/// `stopping_git_removes_its_lock_in_a_desktop_app`).
fn check_stopping_removes_the_lock() -> Duration {
    let base = temporary_folder();
    let repo = TestRepo::init(&base, "repo", "main");
    repo.write("x.txt", "x\n");
    repo.commit_all("first");
    script(&repo.path().join(".git/hooks/pre-commit"), &heartbeat("beat"));
    repo.write("x.txt", "changed\n");
    let cancel = CancelToken::new();
    let options = RunOptions { cancel: cancel.clone(), ..Default::default() };
    let elapsed = thread::scope(|scope| {
        let run = scope.spawn(|| RUNNER.run(&["commit", "-a", "-m", "x"], repo.path(), options));
        assert!(wait_until(|| repo.exists("beat")));
        assert!(repo.exists(".git/index.lock"));
        let start = Instant::now();
        cancel.cancel();
        assert!(run.join().unwrap().unwrap_err().is_cancelled());
        let elapsed = start.elapsed();
        // Killed at once: git was not asked first. After 2 s: it ignored the request.
        assert!(!repo.exists(".git/index.lock"), "the lock is still there after {elapsed:?}");
        elapsed
    });
    assert!(!is_beating(&repo.path().join("beat")));
    elapsed
}

#[cfg(unix)]
#[test]
fn stopping_git_removes_its_lock() {
    check_stopping_removes_the_lock();
}

#[cfg(windows)]
#[test]
#[ignore = "gives up the console: run it alone, with --ignored"]
fn stopping_git_removes_its_lock_in_a_desktop_app() {
    // SAFETY: plain system call.
    unsafe { windows_sys::Win32::System::Console::FreeConsole() };
    // The Ctrl+C also reaches this process: at the wrong moment, it would end it.
    let fastest = (0..20).map(|_| check_stopping_removes_the_lock()).min().unwrap();
    // What a hook that ignores the Ctrl+C is given before it is killed. Another second would mean that this process
    // waited in vain for its own Ctrl+C.
    assert!(fastest < crate::process::KILL_GRACE + Duration::from_millis(500), "{fastest:?}");
}

/// What the child gets: a session of its own, without a terminal, and nothing open besides its three streams.
#[cfg(unix)]
#[test]
fn the_child_is_isolated() {
    use std::os::fd::AsRawFd;

    let folder = temporary_folder();
    let file = std::fs::File::create(folder.join("open")).unwrap();
    // Not marked to be closed, as the descriptors of careless libraries are.
    // SAFETY: the descriptor is open.
    unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) };
    let output = sh("ps -o pid=,pgid= -p $$; (: < /dev/tty) 2>/dev/null && echo terminal; cat; pwd");
    let output = String::from_utf8(output.stdout).unwrap();
    let mut lines = output.lines();
    let ids: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
    assert_eq!(ids[0], ids[1]);
    let folder = std::env::temp_dir().canonicalize().unwrap();
    assert_eq!(lines.collect::<Vec<_>>(), [folder.to_str().unwrap()]);
    if cfg!(target_os = "macos") {
        let descriptor = file.as_raw_fd();
        assert_ne!(sh(&format!("[ -e /dev/fd/{descriptor} ]")).exit_code, 0);
    }
}

/// Signals that this process ignores are not ignored by the child (Rust ignores SIGPIPE).
#[cfg(unix)]
#[test]
fn a_closed_pipe_ends_the_child() {
    let output = sh("(while echo x; do :; done) | head -1; kill -PIPE $$; echo ignored");
    assert_eq!((output.exit_code, output.stdout.as_slice()), (128 + 13, b"x\n".as_slice()));
}
