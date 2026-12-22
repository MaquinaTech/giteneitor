use crate::github::{PullRequest, is_newer, newest_version};
use crate::ui::{ChecksState, PullRequestState};

fn pull_request(more: &str) -> PullRequest {
    let json =
        format!(r#"[{{"number":12,"title":"Cart","url":"https://github.com/a/b/pull/12","state":"OPEN"{more}}}]"#);
    PullRequest::parse(&json).unwrap()
}

#[test]
fn the_state_of_a_pull_request() {
    let found = pull_request("");
    assert_eq!((found.number, found.title.as_str()), (12, "Cart"));
    assert_eq!((found.state, found.checks), (PullRequestState::Open, ChecksState::None));
    assert!(found.is_open());
    assert_eq!(pull_request(r#","isDraft":true"#).state, PullRequestState::Draft);
    assert_eq!(pull_request(r#","reviewDecision":"APPROVED""#).state, PullRequestState::Approved);
    assert_eq!(pull_request(r#","reviewDecision":"CHANGES_REQUESTED""#).state, PullRequestState::ChangesRequested);
    assert!(PullRequest::parse("[]").is_none());
    // The branch of a fork can have the same name.
    assert!(PullRequest::parse(r#"[{"number":1,"url":"https://x","isCrossRepository":true}]"#).is_none());
    assert!(PullRequest::parse("not json").is_none());
    // It is opened in the browser: nothing but a web page.
    assert!(PullRequest::parse(r#"[{"number":1,"url":"file:///etc/passwd"}]"#).is_none());
}

#[test]
fn the_worst_check_counts() {
    let checks = |list: &str| pull_request(&format!(r#","statusCheckRollup":[{list}]"#)).checks;
    let (passed, skipped) = (r#"{"status":"COMPLETED","conclusion":"SUCCESS"}"#, r#"{"conclusion":"SKIPPED"}"#);
    let (running, failed) = (r#"{"status":"IN_PROGRESS","conclusion":""}"#, r#"{"state":"FAILURE"}"#);
    assert_eq!(checks(skipped), ChecksState::None);
    assert_eq!(checks(&format!("{passed},{skipped}")), ChecksState::Passed);
    assert_eq!(checks(&format!("{passed},{running}")), ChecksState::Running);
    assert_eq!(checks(&format!("{running},{failed},{passed}")), ChecksState::Failed);
}

#[test]
fn the_newest_version() {
    let tags = ["v2.0.1", "v2.10.0", "v2.9.3", "v3.0.0-beta", "other"];
    let output: String = tags.iter().map(|tag| format!("0123\trefs/tags/{tag}\n")).collect();
    assert_eq!(newest_version(&output).as_deref(), Some("2.10.0"));
    assert_eq!(newest_version(""), None);
    assert!(is_newer("2.10.0", "2.9.3"));
    assert!(!is_newer("2.1.0", "2.1.0") && !is_newer("2.0.9", "2.1.0") && !is_newer("", "2.1.0"));
}
