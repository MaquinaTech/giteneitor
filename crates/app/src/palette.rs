//! Finds repositories, groups, branches and actions from the keyboard.

use std::path::PathBuf;
use std::rc::Rc;

use giteneitor_core::fuzzy_filter;
use slint::{ComponentHandle, SharedString};

use crate::app::App;
use crate::document::visible;
use crate::repo::RepoModel;
use crate::tasks::spawn;
use crate::ui::{Action, PaletteIcon, Repo, Strings};

/// What is shown. More would not be read: another letter finds it.
const MAX_ITEMS: usize = 60;

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Run(Action),
    Settings,
    Group(String),
    Repository(PathBuf),
    /// Switches to the branch with this reference.
    Branch(String),
}

#[derive(Clone, Debug)]
pub struct PaletteItem {
    pub command: Command,
    pub icon: PaletteIcon,
    pub title: SharedString,
    pub subtitle: SharedString,
}

#[derive(Default)]
pub struct Palette {
    query: String,
    pub items: Vec<PaletteItem>,
    pub highlighted: usize,
}

impl App {
    pub fn open_palette(self: &Rc<Self>) {
        self.close_branches();
        *self.palette.borrow_mut() = Some(Palette::default());
        if let Some(window) = self.window.upgrade() {
            window.global::<crate::ui::Palette>().set_query("".into());
        }
        self.search_palette("");
        // The branches of the open repository are not always loaded.
        if let Some(repo) = self.selected_repo() {
            let app = self.clone();
            spawn(async move {
                repo.load_branches().await;
                app.update_palette();
            });
        }
    }

    pub fn close_palette(&self) {
        if self.palette.take().is_some() {
            self.changed();
        }
    }

    pub fn search_palette(&self, query: &str) {
        if let Some(palette) = &mut *self.palette.borrow_mut() {
            palette.query = query.to_owned();
            palette.highlighted = 0;
        }
        self.update_palette();
    }

    /// Looks for the items again. The highlighted one stays while it is there.
    fn update_palette(&self) {
        let Some(query) = self.palette.borrow().as_ref().map(|palette| palette.query.clone()) else { return };
        let items = self.palette_items().into_iter().map(|item| (format!("{} {}", item.title, item.subtitle), item));
        let found = fuzzy_filter(items, &query, |(text, _)| text);
        let items: Vec<PaletteItem> = found.into_iter().map(|(_, item)| item).take(MAX_ITEMS).collect();
        if let Some(palette) = &mut *self.palette.borrow_mut() {
            let highlighted = palette.items.get(palette.highlighted).map(|item| &item.command);
            let same = items.iter().position(|item| Some(&item.command) == highlighted);
            // The first one is only highlighted because it is the first.
            palette.highlighted = same.filter(|_| palette.highlighted > 0).unwrap_or(0);
            palette.items = items;
        }
        self.changed();
    }

    /// Highlights the previous (-1) or next (1) item, and returns its position.
    pub fn move_in_palette(&self, step: i32) -> i32 {
        let mut palette = self.palette.borrow_mut();
        let Some(palette) = &mut *palette else { return 0 };
        let last = palette.items.len().saturating_sub(1);
        palette.highlighted = palette.highlighted.saturating_add_signed(step as isize).min(last);
        self.changed();
        palette.highlighted as i32
    }

    /// Does what the item says, or the highlighted one, and closes the palette.
    pub fn accept_in_palette(self: &Rc<Self>, index: Option<usize>) {
        let command = self.palette.borrow().as_ref().and_then(|palette| {
            palette.items.get(index.unwrap_or(palette.highlighted)).map(|item| item.command.clone())
        });
        let Some(command) = command else { return };
        self.close_palette();
        match command {
            Command::Run(action) => self.run(action),
            Command::Settings => {
                if let Some(window) = self.window.upgrade() {
                    window.set_settings_open(true);
                }
            }
            Command::Group(name) => self.select_group(&name),
            Command::Repository(path) => self.select(Some(path)),
            Command::Branch(reference) => {
                let Some(repo) = self.selected_repo() else { return };
                let branch = repo.branches.borrow().iter().find(|branch| branch.reference == reference).cloned();
                if let Some(branch) = branch {
                    spawn(async move { repo.checkout(branch).await });
                }
            }
        }
    }

    fn palette_items(&self) -> Vec<PaletteItem> {
        let Some(window) = self.window.upgrade() else { return Vec::new() };
        let strings = window.global::<Strings>();
        let item = |command, icon, title: SharedString, subtitle: &str| PaletteItem {
            command,
            icon,
            title,
            subtitle: subtitle.into(),
        };
        let selected = self.selected_repo();
        let mut items = Vec::new();
        if let Some(repo) = &selected {
            let actions = repo_actions(repo).into_iter();
            // The names that depend on the user's apps and on the remote are those of the menus.
            let ui = window.global::<Repo>();
            let title = |action| strings.invoke_palette_action(action, ui.get_editor(), ui.get_terminal());
            items.extend(
                actions.map(|(action, icon)| item(Command::Run(action), icon, title(action), &visible(&repo.name))),
            );
        }
        let repos = self.repos.borrow();
        let mut groups: Vec<(String, i32)> = Vec::new();
        for group in repos.iter().filter_map(|repo| repo.group.borrow().clone()) {
            match groups.iter_mut().find(|(name, _)| *name == group) {
                Some((_, count)) => *count += 1,
                None => groups.push((group, 1)),
            }
        }
        for (group, count) in groups {
            let (title, subtitle) =
                (strings.invoke_whole_group(visible(&group).into()), strings.invoke_group_size(count));
            items.push(item(Command::Group(group), PaletteIcon::Group, title, &subtitle));
        }
        for repo in repos.iter() {
            let details: Vec<String> =
                [repo.group.borrow().clone(), repo.head().branch].into_iter().flatten().collect();
            let command = Command::Repository(repo.path.clone());
            items.push(item(
                command,
                PaletteIcon::Repository,
                visible(&repo.name).into(),
                &visible(&details.join(" · ")),
            ));
        }
        if let Some(repo) = selected.filter(|repo| repo.operation.get().is_none() && !repo.is_busy()) {
            let branches = repo.branches.borrow();
            // A remote branch that is already here is the same one.
            let is_local = |name: &str| branches.iter().any(|branch| !branch.is_remote() && branch.name == name);
            let shown = |branch: &&giteneitor_core::Branch| {
                !branch.is_current
                    && !(branch.is_remote() && (branch.local_name() == "HEAD" || is_local(branch.local_name())))
            };
            for branch in branches.iter().filter(shown) {
                let icon = if branch.is_remote() { PaletteIcon::RemoteBranch } else { PaletteIcon::Branch };
                let title = strings.invoke_switch_to(visible(&branch.name).into());
                items.push(item(
                    Command::Branch(branch.reference.clone()),
                    icon,
                    title,
                    &strings.invoke_branch_of(visible(&repo.name).into()),
                ));
            }
        }
        for (action, icon) in [(Action::FetchAll, PaletteIcon::Fetch), (Action::Scan, PaletteIcon::Refresh)] {
            let title = strings.invoke_palette_action(action, "".into(), "".into());
            items.push(item(Command::Run(action), icon, title, ""));
        }
        items.push(item(Command::Settings, PaletteIcon::Settings, strings.invoke_settings(), ""));
        items
    }
}

/// What can be done now in a repository.
fn repo_actions(repo: &RepoModel) -> Vec<(Action, PaletteIcon)> {
    let is_free = !repo.is_busy();
    let status = repo.status();
    [
        (is_free && repo.can_pull(), Action::Pull, PaletteIcon::Pull),
        (is_free && repo.can_push(), Action::Push, PaletteIcon::Push),
        (is_free, Action::Fetch, PaletteIcon::Fetch),
        (true, Action::SwitchBranch, PaletteIcon::Branch),
        (is_free && repo.can_merge(), Action::MergeBranch, PaletteIcon::Merge),
        (is_free && status.unstaged().next().is_some(), Action::StageAll, PaletteIcon::Stage),
        (true, Action::OpenEditor, PaletteIcon::Open),
        (true, Action::OpenTerminal, PaletteIcon::Open),
        (true, Action::ShowInFiles, PaletteIcon::Repository),
        (true, Action::OpenWeb, PaletteIcon::Open),
        (repo.pull_request_url().is_some(), Action::CreatePullRequest, PaletteIcon::PullRequest),
        (repo.pull_request.borrow().is_some(), Action::OpenPullRequest, PaletteIcon::PullRequest),
        (repo.can_review(), Action::ReviewBranch, PaletteIcon::Review),
        (is_free && repo.can_merge(), Action::NewWorktree, PaletteIcon::Worktree),
        (is_free && repo.is_worktree(), Action::RemoveWorktree, PaletteIcon::Worktree),
        (!repo.needs_permission(), Action::RestorePoints, PaletteIcon::Restore),
    ]
    .into_iter()
    .filter_map(|(is_possible, action, icon)| is_possible.then_some((action, icon)))
    .collect()
}
