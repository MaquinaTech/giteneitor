use std::time::{SystemTime, UNIX_EPOCH};

use giteneitor_core::Branch;

use crate::branches::{Choice, Found, age, name_problem};
use crate::ui::{AgeUnit, BranchPurpose, NameProblem};

/// `*main` is the current branch and `origin/…` a remote one.
fn branches(names: &[&str]) -> Vec<Branch> {
    let branch = |name: &&str| {
        let folder = if name.starts_with("origin/") { "remotes" } else { "heads" };
        let (name, is_current) = (name.trim_start_matches('*').to_owned(), name.starts_with('*'));
        Branch { reference: format!("refs/{folder}/{name}"), name, is_current, ..Default::default() }
    };
    names.iter().map(branch).collect()
}

fn names(branches: &[Branch]) -> Vec<&str> {
    branches.iter().map(|branch| branch.name.as_str()).collect()
}

const NAMES: [&str; 6] =
    ["*main", "feature/devel-tools", "fix", "origin/main", "origin/devel", "origin/feature/devel-tools"];

fn switch(query: &str) -> Found {
    Found::new(BranchPurpose::Switch, &branches(&NAMES), query, Some("origin/main".into()))
}

fn branch(reference: &str) -> Option<Choice> {
    Some(Choice::Branch(reference.into()))
}

#[test]
fn remote_branches_with_a_local_one_are_not_repeated() {
    let found = switch("");
    assert_eq!(names(&found.local), ["main", "feature/devel-tools", "fix"]);
    assert_eq!(names(&found.remote), ["origin/devel"]);
    assert_eq!((found.new.as_deref(), found.problem), (None, None));
    // Nothing is suggested before typing: Return must not switch by itself.
    assert_eq!(found.best(""), None);
}

#[test]
fn a_search_suggests_a_branch_or_a_new_one() {
    // The exact name goes before those that contain it, and it cannot be created again.
    let found = switch("Devel");
    assert_eq!(found.best("Devel"), branch("refs/remotes/origin/devel"));
    assert_eq!(switch("devel").new, None);
    assert_eq!(switch("tools").best("tools"), branch("refs/heads/feature/devel-tools"));
    // Similar letters are not a search, but a new name.
    let found = switch(" my new idea ");
    assert_eq!((found.new.as_deref(), found.best("my new idea")), (Some("my-new-idea"), Some(Choice::Create)));
    assert_eq!(switch("a..b").new, None);
    assert_eq!(switch("a..b").problem, Some(NameProblem::Invalid));
}

#[test]
fn any_other_branch_can_be_merged() {
    let found = Found::new(BranchPurpose::Merge, &branches(&NAMES), "", None);
    assert_eq!(
        names(&found.all),
        ["feature/devel-tools", "fix", "origin/main", "origin/devel", "origin/feature/devel-tools"]
    );
    let found = Found::new(BranchPurpose::Merge, &branches(&NAMES), "nothing", None);
    assert!(found.all.is_empty() && found.new.is_none() && found.best("nothing").is_none());
}

/// The same answers as git's.
#[test]
fn names_are_checked_as_git_does() {
    let names = [
        "a",
        "feature/a",
        "a-b_c",
        "ñandú",
        "a@b",
        "a.b",
        "",
        "-a",
        "/a",
        "a/",
        "a.",
        "a.lock",
        "a.lock/b",
        "a..b",
        "a//b",
        "a@{b",
        "HEAD",
        ".a",
        "a/.b",
        "a b",
        "a~b",
        "a^b",
        "a:b",
        "a?b",
        "a*b",
        "a[b",
        "a\\b",
        "a\tb",
    ];
    for name in names.into_iter().filter(|name| !name.is_empty()) {
        let git = std::process::Command::new("git").args(["check-ref-format", "--branch", name]).output().unwrap();
        assert_eq!(name_problem(name).is_none(), git.status.success(), "{name:?}");
    }
    // Git takes it, and then reads it as HEAD.
    assert!(name_problem("@").is_some());
}

#[test]
fn ages_use_the_biggest_unit() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    let ago = |seconds: i64| age(now - seconds);
    let day = 24 * 3600;
    assert_eq!(ago(30), (AgeUnit::Now, 0));
    assert_eq!(ago(-500), (AgeUnit::Now, 0));
    assert_eq!(ago(61), (AgeUnit::Minutes, 1));
    assert_eq!(ago(3 * 3600), (AgeUnit::Hours, 3));
    assert_eq!(ago(6 * day), (AgeUnit::Days, 6));
    assert_eq!(ago(20 * day), (AgeUnit::Weeks, 2));
    assert_eq!(ago(200 * day), (AgeUnit::Months, 6));
    assert_eq!(ago(800 * day), (AgeUnit::Years, 2));
}
