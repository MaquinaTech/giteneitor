//! Uses the real window, without a screen, on real repositories.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery};
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, SharedString};

use super::Folder;
use crate::app::App;
use crate::repo::Item;
use crate::tasks::{Queue, for_each, sleep};
use crate::ui::*;
use crate::view;

/// A repository with a remote, for the test to see what the app really did.
struct Repo(PathBuf);

impl Repo {
    fn new(root: &Folder, name: &str) -> Self {
        let (remote, repo) = (root.join(format!("remotes/{name}.git")), Self(root.join("repos").join(name)));
        fs::create_dir_all(&remote).unwrap();
        fs::create_dir_all(&repo.0).unwrap();
        Self(remote.clone()).git(&["init", "-q", "--bare", "-b", "main"]);
        repo.git(&["init", "-q", "-b", "main"]);
        for (name, value) in [
            ("user.name", "Test"),
            ("user.email", "test@example.com"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", ".git/hooks"),
            ("core.autocrlf", "false"),
            ("push.default", "simple"),
        ] {
            repo.git(&["config", name, value]);
        }
        repo.git(&["remote", "add", "origin", remote.to_str().unwrap()]);
        repo.write("a.txt", "one\ntwo\nthree\n");
        repo.git(&["add", "--all"]);
        repo.git(&["commit", "-qm", "first"]);
        repo.git(&["push", "-qu", "origin", "main"]);
        repo.git(&["switch", "-qc", "feature"]);
        repo
    }

    fn git(&self, arguments: &[&str]) -> String {
        let output = Command::new("git").args(arguments).current_dir(&self.0).output().unwrap();
        assert!(output.status.success(), "git {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().trim_end().to_owned()
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap()
    }
}

struct Screen(MainWindow);

impl Screen {
    fn all(&self, role: AccessibleRole) -> Vec<ElementHandle> {
        ElementQuery::from_root(&self.0).match_descendants().match_accessible_role(role).find_all()
    }

    fn labels(&self, role: AccessibleRole) -> Vec<SharedString> {
        self.all(role).iter().filter_map(|element| element.accessible_label()).collect()
    }

    /// Waits for `condition`, or fails showing what there is on the screen.
    async fn until(&self, what: &str, condition: impl Fn() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "waited for {what}\nrows: {:#?}\nbuttons: {:?}\ntexts: {:?}",
                self.labels(AccessibleRole::ListItem),
                self.labels(AccessibleRole::Button),
                self.labels(AccessibleRole::Text)
            );
            sleep(Duration::from_millis(20)).await;
        }
    }

    /// The element with that role whose label starts like that, as soon as it exists and is enabled. A dialog is over
    /// the rest, so the last one is it.
    async fn find(&self, role: AccessibleRole, label: &str) -> ElementHandle {
        let find = || {
            self.all(role).into_iter().rfind(|element| {
                element.accessible_label().is_some_and(|text| text.starts_with(label))
                    && element.accessible_enabled() != Some(false)
            })
        };
        self.until(label, || find().is_some()).await;
        find().unwrap()
    }

    async fn click(&self, role: AccessibleRole, label: &str) {
        self.find(role, label).await.single_click(PointerEventButton::Left).await;
    }

    async fn button(&self, label: &str) {
        self.click(AccessibleRole::Button, label).await;
    }

    async fn sees(&self, role: AccessibleRole, label: &str) {
        self.find(role, label).await;
    }

    async fn dialog_closes(&self) {
        self.until("no dialog", || !self.0.global::<Dialog>().get_open()).await;
    }

    async fn search(&self, field: &str, text: &str) {
        self.find(AccessibleRole::TextInput, field).await.set_accessible_value(text);
    }

    async fn message(&self, text: &str) {
        self.find(AccessibleRole::TextInput, "Commit message").await.set_accessible_value(text);
    }
}

/// One test, because the interface can only be started once per process.
#[test]
fn the_window_works_on_real_repositories() {
    use AccessibleRole::{Button, ListItem, RadioButton, Text, TextInput};
    i_slint_backend_testing::init_integration_test_with_system_time();
    let root = Folder::new();
    let (work, other) = (Repo::new(&root, "work"), Repo::new(&root, "other"));
    work.write("a.txt", "one\n2\nthree\n");
    work.write("new.txt", "new\n");

    let window = MainWindow::new().unwrap();
    // Not the system's language.
    slint::select_bundled_translation("").unwrap();
    let app = App::start(&window, Some(root.join("repos").to_string_lossy().into_owned()));
    view::connect(&window, &app);
    window.show().unwrap();
    let screen = Screen(window.clone_strong());
    let window = window.clone_strong();

    let script = async move {
        // The repositories of the folder, with their state.
        screen.sees(ListItem, "other, feature").await;
        screen.click(ListItem, "work, feature, 2 changed files").await;

        // The diff of a file.
        screen.click(ListItem, "a.txt, Modified, Unstaged").await;
        screen.sees(Text, "Removed: two").await;
        screen.sees(Text, "Added: 2").await;
        screen.sees(Text, "1 line added, 1 line removed").await;

        // Staging it, and a commit with only that.
        screen.find(ListItem, "a.txt").await.double_click(PointerEventButton::Left).await;
        screen.sees(ListItem, "a.txt, Modified, Staged").await;
        assert_eq!(work.git(&["status", "--short"]), "M  a.txt\n?? new.txt");
        screen.message("Change a line\n\nWhy: a test").await;
        screen.button("Commit (1)").await;
        screen.sees(Text, "Committed").await;
        assert_eq!(work.git(&["log", "-1", "--format=%B"]), "Change a line\n\nWhy: a test");
        screen.until("the changes left", || work.git(&["status", "--short"]) == "?? new.txt").await;

        // Changes made outside of the app appear by themselves.
        work.write("a.txt", "from outside\n");
        screen.click(ListItem, "a.txt, Modified, Unstaged").await;
        screen.sees(Text, "Added: from outside").await;

        // Discarding asks first.
        let discard = |app: &Rc<App>| app.run_on_files(FileAction::Discard);
        discard(&app);
        screen.button("Cancel").await;
        screen.dialog_closes().await;
        assert_eq!(work.read("a.txt"), "from outside\n");
        discard(&app);
        screen.button("Discard").await;
        screen.until("the file as it was", || work.read("a.txt") == "one\n2\nthree\n").await;

        // Without anything staged everything goes in, and the branch is published.
        screen.message("Add a file").await;
        screen.button("Commit and Push").await;
        screen.sees(Text, "Branch feature published").await;
        assert_eq!(work.git(&["rev-parse", "origin/feature"]), work.git(&["rev-parse", "HEAD"]));
        screen.sees(Text, "All Clean").await;

        // A protected branch asks before pushing.
        screen.click(ListItem, "other").await;
        other.git(&["switch", "-q", "main"]);
        other.git(&["commit", "-q", "--allow-empty", "-m", "on main"]);
        screen.button("Push 1").await;
        screen.sees(Text, "Push to the protected branch “main”?").await;
        screen.button("Cancel").await;
        screen.dialog_closes().await;
        assert_eq!(other.git(&["rev-parse", "origin/main"]), other.git(&["rev-parse", "HEAD~"]));

        // An error of git is explained.
        other.git(&["remote", "set-url", "origin", "does-not-exist"]);
        screen.button("Fetch").await;
        screen.sees(Text, "other: ").await;

        // A conflict: choosing a version and completing the merge.
        other.git(&["switch", "-q", "feature"]);
        other.write("a.txt", "ours\n");
        other.git(&["commit", "-qam", "ours"]);
        other.git(&["switch", "-qC", "theirs", "main"]);
        other.write("a.txt", "theirs\n");
        other.git(&["commit", "-qam", "theirs"]);
        Command::new("git").args(["merge", "-q", "feature"]).current_dir(&other.0).output().unwrap();
        screen.click(ListItem, "a.txt, Conflicted").await;
        // Edited outside while it is being resolved: nothing is written until the user looks at it again.
        let conflicted = other.read("a.txt");
        screen.click(RadioButton, "Conflict 1: Mine").await;
        screen.sees(Text, "1 of 1 resolved").await;
        app.set_active(false);
        other.write("a.txt", &format!("new\n{conflicted}"));
        screen.button("Save and Mark Resolved").await;
        screen.sees(Text, "a.txt changed on disk").await;
        screen.sees(Text, "0 of 1 resolved").await;
        assert_eq!(other.read("a.txt"), format!("new\n{conflicted}"));
        app.set_active(true);
        screen.click(RadioButton, "Conflict 1: Incoming").await;
        screen.button("Save and Mark Resolved").await;
        screen.button("Complete Merge").await;
        screen.until("the merge", || other.git(&["log", "-1", "--format=%P"]).contains(' ')).await;
        assert_eq!(other.read("a.txt"), "new\nours\n");

        // Another branch, a new one from the remote's and a merge that also has conflicts.
        screen.sees(Text, "Unpublished Branch").await;
        screen.button("Branch theirs").await;
        screen.sees(TextInput, "Search or create a branch").await;
        // A click outside closes the panel.
        screen.button("Fetch").await;
        screen.until("no panel", || window.global::<Branches>().get_purpose() == BranchPurpose::None).await;
        assert!(app.selected_repo().is_some_and(|repo| !repo.is_busy()));
        screen.button("Branch theirs").await;
        screen.search("Search or create a branch", "feature").await;
        screen.click(ListItem, "feature, ours").await;
        app.accept_branch(true);
        screen.sees(Text, "Now on feature").await;
        assert_eq!(other.git(&["branch", "--show-current"]), "feature");
        screen.button("Branch feature").await;
        screen.search("Search or create a branch", "new idea").await;
        screen.click(ListItem, "Create “new-idea” from origin/main").await;
        screen.sees(Text, "Branch new-idea created").await;
        assert_eq!(other.git(&["rev-parse", "new-idea"]), other.git(&["rev-parse", "origin/main"]));
        other.write("a.txt", "mine\n");
        other.git(&["commit", "-qam", "mine"]);
        screen.button("Merge Branch…").await;
        screen.search("Search branches", "feature").await;
        // The remote does not exist: without fetching first.
        window.global::<Branches>().set_fetch_first(false);
        screen.click(Button, "Merge").await;
        screen.sees(Text, "1 file with conflicts").await;
        assert_eq!(other.git(&["status", "--short"]), "UU a.txt");
        assert!(!app.settings.borrow().fetch_before_merge);

        // The settings are applied at once.
        app.run_in_sidebar(&other.0, SidebarAction::Hide);
        screen.until("the repository is hidden", || app.repo(&other.0).is_none()).await;
        window.set_settings_open(true);
        screen.click(RadioButton, "Automatic fetch: Every 5 minutes").await;
        assert_eq!(app.settings.borrow().auto_fetch_minutes, 5);
        screen.search("Protected branches", "main, feat*, ").await;
        assert!(app.settings.borrow().is_protected("feature"));
        screen.search("Default merge source", " develop ").await;
        assert_eq!(app.settings.borrow().merge_source_branch, "develop");
        screen.button("Show ").await;
        screen.sees(ListItem, "other, new-idea").await;
        assert!(app.settings.borrow().hidden_repos.is_empty());
        screen.button("Close").await;
        screen.until("the settings closed", || !window.get_settings_open()).await;

        // In Spanish.
        slint::select_bundled_translation("es").unwrap();
        screen.sees(Text, "2 repos").await;
        slint::select_bundled_translation("").unwrap();

        // What the icon of the menu bar would say: only what has something pending.
        let pending: Vec<String> = app.pending().into_iter().map(|(_, text)| text).collect();
        assert_eq!(pending, ["other (new-idea)  ±1"]);

        // Everything in a folder, at once.
        let (one, two) = (Repo::new(&root, "team/one"), Repo::new(&root, "team/two"));
        two.git(&["branch", "-qD", "main"]);
        two.git(&["remote", "remove", "origin"]);
        app.scan().await;
        screen.button("team, group").await;
        screen.search("Branch for all", "main").await;
        screen.button("Switch All").await;
        screen.button("Switch Branch").await;
        screen.sees(Text, "Branch switch: 1 done · 1 skipped").await;
        screen.sees(ListItem, "two, feature, Branch doesn't exist").await;
        assert_eq!(one.git(&["branch", "--show-current"]), "main");
        assert_eq!(two.git(&["branch", "--show-current"]), "feature");

        // The command palette finds repositories and branches.
        app.run(Action::Palette);
        screen.search("Repository, branch or action", "team one").await;
        window.global::<Palette>().invoke_accept();
        screen.until("the repository opened", || app.is_selected(&one.0)).await;
        app.run(Action::Palette);
        // Its branches are read when it opens, and may be too far down the list to be drawn.
        let has_branches =
            || app.palette.borrow().iter().any(|open| open.items.iter().any(|item| item.title == "Switch to feature"));
        screen.until("the branches", has_branches).await;
        screen.search("Repository, branch or action", "switch feature").await;
        window.global::<Palette>().invoke_accept();
        screen.until("the branch changed", || one.git(&["branch", "--show-current"]) == "feature").await;
        assert!(app.palette.borrow().is_none());

        only_what_is_on_the_screen(&screen, &app, &one).await;
        programs_need_permission(&screen, &app, &root).await;
        tasks_wait_for_each_other().await;
        slint::quit_event_loop().unwrap();
    };
    slint::spawn_local(script).unwrap();
    slint::run_event_loop().unwrap();
}

/// `one` is on `feature`, without changes, and selected.
async fn only_what_is_on_the_screen(screen: &Screen, app: &Rc<App>, one: &Repo) {
    use AccessibleRole::ListItem;
    let repo = app.selected_repo().unwrap();

    // A commit as soon as a file has been staged has only that file.
    one.write("a.txt", "staged\n");
    one.write("new.txt", "new\n");
    screen.click(ListItem, "one, feature, 2 changed files").await;
    app.toggle_files(&repo, vec![Item { path: "a.txt".into(), staged: false }]);
    screen.until("the index", || one.git(&["diff", "--cached", "--name-only"]) == "a.txt" && !repo.is_busy()).await;
    repo.set_message("Only one".into());
    repo.commit(false).await;
    assert_eq!(one.git(&["show", "--format=", "--name-only", "HEAD"]), "a.txt");

    // A file that nobody has seen is not committed.
    app.set_active(false);
    one.write("secret.env", "secret\n");
    let head = one.git(&["rev-parse", "HEAD"]);
    repo.set_message("Everything".into());
    repo.commit(false).await;
    assert_eq!(one.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(repo.message.borrow().as_str(), "Everything");
    app.set_active(true);
    // The user sees it now.
    screen.until("the new file", || repo.change_count() == 2 && !repo.is_busy()).await;
    repo.commit(false).await;
    assert_eq!(one.git(&["status", "--short"]), "");

    // The branch that another program changes right after an operation is noticed.
    repo.fetch().await;
    one.git(&["switch", "-qc", "elsewhere"]);
    screen.until("the new branch", || repo.head().branch.as_deref() == Some("elsewhere")).await;

    // Stopping what is done in a group does not stop what the user started in one of its repositories.
    let hook = one.0.join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\nsleep 1\n").unwrap();
    #[cfg(unix)]
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    one.write("a.txt", "slow\n");
    screen.until("the change", || repo.change_count() == 1 && !repo.is_busy()).await;
    repo.set_message("Slow".into());
    let committing = repo.clone();
    crate::tasks::spawn(async move { committing.commit(false).await });
    screen.until("the commit", || repo.activity.get() == Activity::Committing).await;
    app.select_group("team");
    app.run_in_group(GroupAction::Fetch);
    app.run_in_group(GroupAction::Stop);
    screen.until("the commit", || one.git(&["log", "-1", "--format=%s"]) == "Slow").await;
    screen.until("the end", || app.running_group.borrow().is_none()).await;

    // Another folder changes the names of the groups, but not what was being written.
    repo.set_message("A draft".into());
    let team = one.0.parent().unwrap().to_string_lossy().into_owned();
    app.update_settings(|settings| settings.root_folders.push(team));
    app.scan().await;
    assert_eq!(app.repo(&one.0).unwrap().message.borrow().as_str(), "A draft");
}

/// The configuration of a repository that was not cloned can name programs: nothing runs them without permission.
async fn programs_need_permission(screen: &Screen, app: &Rc<App>, root: &Folder) {
    use AccessibleRole::{ListItem, Text};
    let trap = Repo::new(root, "trap");
    let marker = root.join("MARKER");
    trap.write(".gitattributes", "*.txt filter=trap\n");
    trap.write("a.txt", "one\ntwo\nTHREE\n");
    let command = format!("touch '{}'; cat", marker.to_string_lossy().replace('\\', "/"));
    trap.git(&["config", "filter.trap.clean", &command]);
    app.scan().await;
    screen.click(ListItem, "trap, Needs your permission").await;
    screen.sees(Text, "Do You Trust This Repository?").await;
    let programs = screen.0.global::<crate::ui::Repo>().get_programs();
    assert_eq!(programs.as_str(), format!("filter.trap.clean = {command}"));
    app.selected_repo().unwrap().fetch().await;
    assert!(!marker.exists());
    screen.button("Trust").await;
    screen.sees(ListItem, "trap, feature, 2 changed files").await;
    assert!(marker.exists());
    // Another command asks again.
    trap.git(&["config", "filter.trap.clean", "cat"]);
    screen.sees(ListItem, "trap, Needs your permission").await;
}

async fn tasks_wait_for_each_other() {
    let queue = Rc::new(Queue::default());
    let order = Rc::new(std::cell::RefCell::new(Vec::new()));
    let (inside, most) = (Rc::new(std::cell::Cell::new(0)), Rc::new(std::cell::Cell::new(0)));
    let seen = order.clone();
    let highest = most.clone();
    for_each((0..5).collect(), 3, move |index: u64| {
        let (queue, order, inside, most) = (queue.clone(), order.clone(), inside.clone(), most.clone());
        async move {
            inside.set(inside.get() + 1);
            most.set(most.get().max(inside.get()));
            let turn = queue.enter().await;
            order.borrow_mut().push((index, "in"));
            // The first ones take longer: they still go first.
            sleep(Duration::from_millis(20 - index * 4)).await;
            order.borrow_mut().push((index, "out"));
            drop(turn);
            inside.set(inside.get() - 1);
        }
    })
    .await;
    let expected: Vec<_> = (0..5).flat_map(|index| [(index, "in"), (index, "out")]).collect();
    assert_eq!(*seen.borrow(), expected);
    assert_eq!(highest.get(), 3);
}
