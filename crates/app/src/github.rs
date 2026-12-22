//! What is asked to GitHub: the state of a branch's pull request, with GitHub's own program (`gh`) and the session that
//! the user has in it, and once a day whether there is a new version of the app.

use std::rc::Rc;
use std::time::{Duration, Instant};

use giteneitor_core::{Environment, GitRunner, RunOptions, find_program, run_program};
use serde_json::Value;

use crate::agents::now;
use crate::app::App;
use crate::repo::RepoModel;
use crate::tasks::{blocking, sleep, spawn};
use crate::ui::{ChecksState, PullRequestState};

const APP: &str = "https://github.com/MaquinaTech/giteneitor";
pub const RELEASES: &str = "https://github.com/MaquinaTech/giteneitor/releases/latest";

const DAY: u64 = 24 * 60 * 60 * 1000;
const TIMEOUT: Duration = Duration::from_secs(20);
/// The state of the same commit is not asked for again before this.
const INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq)]
pub struct PullRequest {
    pub number: i32,
    pub title: String,
    pub url: String,
    pub state: PullRequestState,
    pub checks: ChecksState,
}

/// A branch, its commit and its commits to push: with another of them, its pull request may be different.
pub type Published = (String, Option<String>, u32);

impl PullRequest {
    /// From what `gh pr list --json` prints: the first one that is not from a fork, whose branch would be another one.
    pub fn parse(json: &str) -> Option<Self> {
        let list: Value = serde_json::from_str(json).ok()?;
        let found = list.as_array()?.iter().find(|found| found["isCrossRepository"].as_bool() != Some(true))?;
        let text = |name: &str| found[name].as_str().unwrap_or_default();
        let url = text("url");
        let checks: Vec<ChecksState> =
            found["statusCheckRollup"].as_array().into_iter().flatten().map(state_of_check).collect();
        let any = |state| checks.contains(&state);
        Some(Self {
            number: i32::try_from(found["number"].as_i64()?).ok()?,
            title: text("title").to_owned(),
            url: Some(url).filter(|url| url.starts_with("https://"))?.to_owned(),
            state: match text("state") {
                "MERGED" => PullRequestState::Merged,
                "CLOSED" => PullRequestState::Closed,
                _ if found["isDraft"].as_bool() == Some(true) => PullRequestState::Draft,
                _ if text("reviewDecision") == "APPROVED" => PullRequestState::Approved,
                _ if text("reviewDecision") == "CHANGES_REQUESTED" => PullRequestState::ChangesRequested,
                _ => PullRequestState::Open,
            },
            checks: if any(ChecksState::Failed) {
                ChecksState::Failed
            } else if any(ChecksState::Running) {
                ChecksState::Running
            } else if any(ChecksState::Passed) {
                ChecksState::Passed
            } else {
                ChecksState::None
            },
        })
    }

    pub fn is_open(&self) -> bool {
        !matches!(self.state, PullRequestState::Merged | PullRequestState::Closed)
    }
}

/// GitHub has two kinds: check runs (`status` and `conclusion`) and commit statuses (`state`).
fn state_of_check(check: &Value) -> ChecksState {
    let text = |name: &str| check[name].as_str().filter(|text| !text.is_empty());
    match text("conclusion").or_else(|| text("state")) {
        Some("SUCCESS") => ChecksState::Passed,
        Some("NEUTRAL" | "SKIPPED") => ChecksState::None,
        Some("PENDING" | "EXPECTED") | None => ChecksState::Running,
        Some(_) => ChecksState::Failed,
    }
}

/// `owner/name` of a page of github.com.
fn repository_name(web: &str) -> Option<&str> {
    let name = web.strip_prefix("https://github.com/")?;
    let is_plain = |character: char| character.is_ascii_alphanumeric() || "-_./".contains(character);
    (name.matches('/').count() == 1 && name.chars().all(is_plain) && !name.starts_with('-')).then_some(name)
}

fn ask_for_pull_request(web: &str, branch: &str, environment: &Environment) -> Option<PullRequest> {
    let name = repository_name(web)?;
    let program = find_program("gh", environment)?;
    let mut environment = environment.clone();
    environment.set("GH_PROMPT_DISABLED", "1");
    environment.set("GH_NO_UPDATE_NOTIFIER", "1");
    let head = format!("--head={branch}");
    let fields = "--json=number,title,url,state,isDraft,reviewDecision,statusCheckRollup,isCrossRepository";
    let arguments = ["pr", "list", "--repo", name, &head, "--state=all", "--limit=10", fields];
    PullRequest::parse(&run_program(&program, &arguments, &environment, TIMEOUT).ok()?)
}

/// The numbers of a version, without the ones that are being tried (`2.1.0-beta`).
fn version(text: &str) -> Option<[u32; 3]> {
    let mut numbers = text.trim_start_matches('v').split('.').map(|number| number.parse().ok());
    let version = [numbers.next()??, numbers.next()??, numbers.next()??];
    numbers.next().is_none().then_some(version)
}

/// The newest version in the output of `git ls-remote --tags`.
pub fn newest_version(output: &str) -> Option<String> {
    let tags = output.lines().filter_map(|line| line.rsplit_once("refs/tags/v")).map(|(_, tag)| tag.trim());
    tags.filter_map(|tag| Some((version(tag)?, tag))).max().map(|(_, tag)| tag.to_owned())
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    version(candidate).zip(version(current)).is_some_and(|(candidate, current)| candidate > current)
}

fn ask_for_version(runner: &GitRunner) -> Option<String> {
    // The page is public: neither credentials nor the configuration of a repository are needed.
    let globals = &["-c", "credential.helper=", "-c", "core.askPass="];
    let options = RunOptions { globals, timeout: Some(TIMEOUT), ..Default::default() };
    let output = runner.run(&["ls-remote", "--tags", "--refs", APP], &std::env::temp_dir(), options).ok()?;
    newest_version(&output.text())
}

impl RepoModel {
    /// Reads the state of the branch's pull request, unless it was just read.
    pub fn load_pull_request(self: &Rc<Self>) {
        let Some(app) = self.app() else { return };
        let head = self.head();
        let published = head.branch.clone().filter(|_| head.upstream.is_some() && !self.is_on_protected_branch());
        let is_wanted = app.settings.borrow().show_pull_requests && !self.needs_permission();
        let (Some(branch), Some(web)) = (published.filter(|_| is_wanted), self.web.borrow().clone()) else {
            self.pull_request.take();
            return;
        };
        if !web.starts_with("https://github.com/") {
            return;
        }
        let key = (branch.clone(), head.commit.clone(), head.ahead);
        let mut asked = self.pull_request_asked.borrow_mut();
        match &*asked {
            Some((known, at)) if *known == key && at.elapsed() < INTERVAL => return,
            // The one of another branch.
            Some((known, _)) if known.0 != branch => drop(self.pull_request.take()),
            _ => {}
        }
        *asked = Some((key.clone(), Instant::now()));
        drop(asked);
        let this = self.clone();
        spawn(async move {
            app.environment_ready().await;
            let environment = app.runner().environment().clone();
            let found = blocking(move || ask_for_pull_request(&web, &branch, &environment)).await;
            // Another one was asked for meanwhile.
            if this.pull_request_asked.borrow().as_ref().is_some_and(|(known, _)| *known == key) {
                *this.pull_request.borrow_mut() = found;
                app.changed();
            }
        });
    }
}

impl App {
    /// Looks at the pull request on the screen while its checks run, and once a day for a new version.
    pub async fn follow_github(self: Rc<Self>) {
        loop {
            sleep(INTERVAL).await;
            if self.is_active() {
                let running = |repo: &Rc<RepoModel>| {
                    repo.pull_request.borrow().as_ref().is_some_and(|found| found.checks == ChecksState::Running)
                };
                if let Some(repo) = self.selected_repo().filter(running) {
                    repo.load_pull_request();
                }
            }
            self.look_for_version().await;
        }
    }

    async fn look_for_version(self: &Rc<Self>) {
        let is_recent = now().saturating_sub(self.versions_asked.get()) < DAY;
        if is_recent || !self.has_storage() || !self.settings.borrow().check_for_updates {
            return;
        }
        self.versions_asked.set(now());
        let runner = self.runner();
        if let Some(newest) = blocking(move || ask_for_version(&runner)).await {
            *self.newest_version.borrow_mut() = newest;
            self.changed();
        }
        self.save_cache();
    }

    /// A version that the user does not have.
    pub fn new_version(&self) -> Option<String> {
        let newest = self.newest_version.borrow().clone();
        let is_wanted = self.settings.borrow().check_for_updates;
        (is_wanted && is_newer(&newest, env!("CARGO_PKG_VERSION"))).then_some(newest)
    }
}
