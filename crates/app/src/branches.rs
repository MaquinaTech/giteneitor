//! The panel that switches to a branch, creates one, merges one or opens one in a new worktree.

use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use giteneitor_core::{Branch, fuzzy_filter};
use slint::ComponentHandle;

use crate::app::App;
use crate::repo::RepoModel;
use crate::tasks::spawn;
use crate::ui::{AgeUnit, BranchPurpose, Branches, NameProblem};
use crate::worktrees::NewBranch;

/// What Return would do.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    /// A branch, by its full reference.
    Branch(String),
    /// Creating the branch that was typed, from the current one.
    Create,
    /// The same, from the branch where changes usually end up (`origin/main`).
    CreateFromBase,
}

pub struct Panel {
    pub purpose: BranchPurpose,
    pub query: String,
    pub highlighted: Option<Choice>,
}

/// What the panel shows for a search.
#[derive(Debug, Default, PartialEq)]
pub struct Found {
    pub local: Vec<Branch>,
    pub remote: Vec<Branch>,
    /// Without sections: the branches that can be merged.
    pub all: Vec<Branch>,
    /// The name of the branch that can be created.
    pub new: Option<String>,
    pub problem: Option<NameProblem>,
    /// Another place to create it from.
    pub base: Option<String>,
}

impl Found {
    pub fn new(purpose: BranchPurpose, branches: &[Branch], query: &str, base: Option<String>) -> Self {
        let search = |branches: Vec<&Branch>| -> Vec<Branch> {
            fuzzy_filter(branches, query.trim(), |branch| &branch.name).into_iter().cloned().collect()
        };
        if purpose == BranchPurpose::Merge {
            let all = search(branches.iter().filter(|branch| !branch.is_current).collect());
            return Self { all, ..Default::default() };
        }
        // A remote branch is only listed when there is no local one with its name.
        let is_local = |name: &str| branches.iter().any(|branch| !branch.is_remote() && branch.name == name);
        let (remote, mut local): (Vec<_>, Vec<_>) = branches.iter().partition(|branch| branch.is_remote());
        if purpose == BranchPurpose::Worktree {
            // A branch cannot be in two folders at once.
            local.retain(|branch| !branch.is_current);
        }
        let remote = remote.into_iter().filter(|branch| !is_local(branch.local_name())).collect();
        let name = query.trim().replace(' ', "-");
        let exists = branches.iter().any(|branch| branch.name == name || branch.local_name() == name);
        let is_new = !name.is_empty() && !exists;
        let problem = if is_new { name_problem(&name) } else { None };
        Self {
            local: search(local),
            remote: search(remote),
            all: Vec::new(),
            new: (is_new && problem.is_none()).then_some(name),
            problem,
            base,
        }
    }

    pub fn branches(&self) -> impl Iterator<Item = &Branch> {
        self.local.iter().chain(&self.remote).chain(&self.all)
    }

    /// Everything that can be highlighted, from top to bottom.
    fn choices(&self) -> Vec<Choice> {
        let mut choices: Vec<Choice> = self.branches().map(|branch| Choice::Branch(branch.reference.clone())).collect();
        if self.new.is_some() {
            choices.push(Choice::Create);
            choices.extend(self.base.as_ref().map(|_| Choice::CreateFromBase));
        }
        choices
    }

    /// What to highlight while typing. A name that is only similar to a branch's is more likely a new branch than a
    /// search.
    pub fn best(&self, query: &str) -> Option<Choice> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return None;
        }
        let exact =
            |branch: &&Branch| [&branch.name, branch.local_name()].iter().any(|name| name.to_lowercase() == query);
        let contains = self.branches().any(|branch| branch.name.to_lowercase().contains(&query));
        if self.new.is_some() && !contains {
            return Some(Choice::Create);
        }
        let branch = self.branches().find(exact).or_else(|| self.branches().next())?;
        Some(Choice::Branch(branch.reference.clone()))
    }
}

/// Why git would not accept `name` for a branch (the rules of `check-ref-format --branch`).
pub fn name_problem(name: &str) -> Option<NameProblem> {
    if name.contains(|character: char| " ~^:?*[\\".contains(character) || character.is_control()) {
        return Some(NameProblem::Characters);
    }
    let is_invalid = name.starts_with(['-', '/'])
        || name.ends_with(['/', '.'])
        || ["..", "//", "@{"].iter().any(|text| name.contains(text))
        || ["@", "HEAD"].contains(&name)
        || name.split('/').any(|part| part.starts_with('.') || part.ends_with(".lock"));
    is_invalid.then_some(NameProblem::Invalid)
}

/// How long ago something happened, in the biggest unit that fits.
pub fn age(date: i64) -> (AgeUnit, i32) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |now| now.as_secs() as i64);
    let minutes = (now - date).max(0) / 60;
    let units = [
        (AgeUnit::Years, 365 * 24 * 60),
        (AgeUnit::Months, 30 * 24 * 60),
        (AgeUnit::Weeks, 7 * 24 * 60),
        (AgeUnit::Days, 24 * 60),
        (AgeUnit::Hours, 60),
        (AgeUnit::Minutes, 1),
    ];
    let unit = units.into_iter().find(|(_, length)| minutes >= *length);
    unit.map_or((AgeUnit::Now, 0), |(unit, length)| (unit, (minutes / length) as i32))
}

impl App {
    pub fn open_branches(self: &Rc<Self>, repo: Rc<RepoModel>, purpose: BranchPurpose) {
        *self.branches.borrow_mut() = Some(Panel { purpose, query: String::new(), highlighted: None });
        if let Some(window) = self.window.upgrade() {
            let ui = window.global::<Branches>();
            ui.set_query("".into());
            ui.set_fetch_first(self.settings.borrow().fetch_before_merge);
        }
        self.highlight_branch(&repo);
        self.changed();
        let app = self.clone();
        spawn(async move {
            repo.load_branches().await;
            app.highlight_branch(&repo);
            // Its default branch may be the one to merge.
            repo.load_remote(false).await;
            app.highlight_branch(&repo);
        });
    }

    pub fn close_branches(&self) {
        if self.branches.take().is_some() {
            self.changed();
        }
    }

    /// The open panel's content.
    pub fn found_branches(&self, repo: &RepoModel) -> Option<Found> {
        let panel = self.branches.borrow();
        let panel = panel.as_ref()?;
        let branches = repo.branches.borrow();
        let base = repo.base_branch().filter(|(base, remote)| {
            repo.head().branch.as_ref() != Some(base) && branches.iter().any(|branch| branch.name == *remote)
        });
        Some(Found::new(panel.purpose, &branches, &panel.query, base.map(|(_, remote)| remote)))
    }

    /// Highlights something that is on the panel, unless the user already did.
    fn highlight_branch(&self, repo: &RepoModel) {
        let Some(found) = self.found_branches(repo).filter(|_| self.is_selected(&repo.path)) else { return };
        let mut panel = self.branches.borrow_mut();
        let Some(panel) = panel.as_mut() else { return };
        if panel.highlighted.as_ref().is_some_and(|choice| found.choices().contains(choice)) {
            return;
        }
        panel.highlighted = match repo.base_branch() {
            Some((base, remote)) if panel.purpose == BranchPurpose::Merge && panel.query.trim().is_empty() => {
                let named = |name: &str| found.all.iter().find(|branch| branch.name == name);
                named(&remote).or_else(|| named(&base)).map(|branch| Choice::Branch(branch.reference.clone()))
            }
            _ => found.best(&panel.query),
        };
        self.changed();
    }

    pub fn search_branches(&self, query: &str) {
        let Some(repo) = self.selected_repo() else { return };
        if let Some(panel) = &mut *self.branches.borrow_mut() {
            panel.query = query.to_owned();
            let is_merge = panel.purpose == BranchPurpose::Merge;
            // What was chosen to merge stays while it is on the list; when switching, the best match is what counts.
            panel.highlighted = panel.highlighted.take().filter(|_| is_merge);
        }
        self.highlight_branch(&repo);
        self.changed();
    }

    pub fn choose_branch(&self, choice: Choice) {
        if let Some(panel) = &mut *self.branches.borrow_mut() {
            panel.highlighted = Some(choice);
        }
        self.changed();
    }

    /// Highlights the previous (-1) or next (1) choice.
    pub fn move_branch(&self, step: i32) {
        let Some(found) = self.selected_repo().and_then(|repo| self.found_branches(&repo)) else { return };
        let choices = found.choices();
        let highlighted = self.branches.borrow().as_ref().and_then(|panel| panel.highlighted.clone());
        let current = highlighted.and_then(|highlighted| choices.iter().position(|choice| *choice == highlighted));
        let next = match current {
            Some(index) => index.saturating_add_signed(step as isize).min(choices.len().saturating_sub(1)),
            None if step > 0 => 0,
            None => choices.len().saturating_sub(1),
        };
        if let Some(choice) = choices.into_iter().nth(next) {
            self.choose_branch(choice);
        }
    }

    /// Does what is highlighted, and closes the panel. With nothing highlighted, nothing happens.
    pub fn accept_branch(self: &Rc<Self>, fetch_first: bool) {
        let Some(repo) = self.selected_repo() else { return };
        let Some(found) = self.found_branches(&repo) else { return };
        let highlighted = self.branches.borrow().as_ref().and_then(|panel| panel.highlighted.clone());
        let Some(choice) = highlighted.filter(|choice| found.choices().contains(choice)) else { return };
        // Taken: a second Return finds no panel.
        let Some(panel) = self.branches.take() else { return };
        self.changed();
        match choice {
            Choice::Branch(reference) => {
                let Some(branch) = found.branches().find(|branch| branch.reference == reference).cloned() else {
                    return;
                };
                if panel.purpose == BranchPurpose::Worktree {
                    spawn(self.clone().create_worktree(repo, NewBranch::Existing(branch)));
                } else if panel.purpose == BranchPurpose::Merge {
                    self.update_settings(|settings| settings.fetch_before_merge = fetch_first);
                    spawn(async move { repo.merge(branch.name, fetch_first).await });
                } else if repo.head().branch.as_ref() != Some(&branch.name) {
                    spawn(async move { repo.checkout(branch).await });
                }
            }
            Choice::Create | Choice::CreateFromBase => {
                let start = found.base.filter(|_| choice == Choice::CreateFromBase);
                if let (Some(name), BranchPurpose::Worktree) = (&found.new, panel.purpose) {
                    spawn(self.clone().create_worktree(repo, NewBranch::New(name.clone(), start)));
                } else if let Some(name) = found.new {
                    spawn(async move { repo.create_branch(name, start).await });
                }
            }
        }
    }
}
