//! Gives the state to the interface, and the interface's events to the state.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use giteneitor_core::{
    Branch, ChangeKind, ConflictKind, FileChange, HunkAction as GitHunkAction, Operation as GitOperation,
    RestoreReason as Reason, Reviewed,
};
use slint::{ComponentHandle, Global, Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

use crate::agents::connect::Connection;
use crate::agents::{Agent, State};
use crate::app::App;
use crate::branches::{Choice, age};
use crate::conflict::Conflict as OpenConflict;
use crate::document::{Document, Kind, Selection, displayed, visible, width};
use crate::group::common_branch;
use crate::openers;
use crate::repo::{DiffState, Item, LoadedDiff, RepoModel, folder_of};
use crate::settings::shown_path;
use crate::tasks::spawn;
use crate::ui::*;

/// Files drawn per section: a huge untracked tree would otherwise make the list slow.
pub const MAX_ROWS: usize = 2_000;
/// Blocks with buttons. In a diff with more, nobody goes block by block.
const MAX_HUNKS: usize = 200;
/// Above this many lines the user is asked before drawing a diff.
const MAX_LINES: usize = 50_000;

/// Changes only the rows that are different, so the rest is not drawn again and the list keeps its position.
pub fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
    for (index, row) in rows.into_iter().enumerate() {
        match model.row_data(index) {
            Some(old) if old == row => {}
            Some(_) => model.set_row_data(index, row),
            None => model.push(row),
        }
    }
}

/// The lines of the diff on screen. Only the visible ones are turned into rows.
#[derive(Default)]
struct DiffModel {
    document: RefCell<Option<Arc<Document>>>,
    selection: Cell<Selection>,
    /// The lines with comments.
    commented: RefCell<HashSet<usize>>,
    notify: ModelNotify,
}

impl DiffModel {
    /// Whether it is another document.
    fn show(&self, document: Option<Arc<Document>>, selection: Selection) -> bool {
        let is_same = match (&*self.document.borrow(), &document) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        let old = self.selection.replace(selection);
        if !is_same {
            *self.document.borrow_mut() = document;
            self.notify.reset();
        } else if old != selection {
            let lines = |selection: Selection| {
                let (start, end) = selection.range();
                if selection.is_empty() { 0..0 } else { start.line..end.line + 1 }
            };
            let count = self.row_count();
            for line in lines(old).chain(lines(selection)).filter(|line| *line < count) {
                if old.in_line(line, usize::MAX) != selection.in_line(line, usize::MAX) {
                    self.notify.row_changed(line);
                }
            }
        }
        !is_same
    }

    fn mark(&self, commented: HashSet<usize>) {
        let old = self.commented.replace(commented);
        let count = self.row_count();
        for line in old.symmetric_difference(&self.commented.borrow()).filter(|line| **line < count) {
            self.notify.row_changed(*line);
        }
    }
}

impl Model for DiffModel {
    type Data = DiffRow;

    fn row_count(&self) -> usize {
        self.document.borrow().as_ref().map_or(0, |document| document.lines.len())
    }

    fn row_data(&self, index: usize) -> Option<DiffRow> {
        let document = self.document.borrow();
        let line = document.as_ref()?.lines.get(index)?;
        let text = &line.text;
        let number = |number: Option<u32>| number.map(|number| number.to_string()).unwrap_or_default().into();
        let (from, to) = line.changed.map_or((text.len(), text.len()), |(from, to)| (from as usize, to as usize));
        let selected = self.selection.get().in_line(index, text.len());
        let part = |from: usize, to: usize| SharedString::from(displayed(text, from, to));
        Some(DiffRow {
            kind: match line.kind {
                Kind::Context => DiffRowKind::Context,
                Kind::Added => DiffRowKind::Added,
                Kind::Removed => DiffRowKind::Removed,
                Kind::Hunk => DiffRowKind::Hunk,
                Kind::Note => DiffRowKind::Note,
            },
            old_number: number(line.old_number),
            new_number: number(line.new_number),
            before: part(0, from),
            changed: part(from, to),
            after: part(to, text.len()),
            unselected: selected.map(|(from, ..)| part(0, from)).unwrap_or_default(),
            selected: selected.map(|(from, to, _)| part(from, to)).unwrap_or_default(),
            selects_end: selected.is_some_and(|(.., goes_on)| goes_on),
            commented: self.commented.borrow().contains(&index),
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

pub struct View {
    sidebar: Rc<VecModel<SidebarRow>>,
    /// Where the arrows went last.
    sidebar_row: Cell<usize>,
    branches: Rc<VecModel<BranchRow>>,
    changes: Rc<VecModel<ChangeRow>>,
    history: Rc<VecModel<SharedString>>,
    toasts: Rc<VecModel<ToastRow>>,
    folders: Rc<VecModel<SharedString>>,
    hidden: Rc<VecModel<SharedString>>,
    group: Rc<VecModel<GroupRow>>,
    palette: Rc<VecModel<PaletteRow>>,
    suggestions: Rc<VecModel<SharedString>>,
    diff: Rc<DiffModel>,
    hunks: Rc<VecModel<i32>>,
    review: Rc<VecModel<ReviewRow>>,
    comments: Rc<VecModel<CommentRow>>,
    points: Rc<VecModel<PointRow>>,
    agents: Rc<VecModel<AgentRow>>,
    conflict: Rc<VecModel<ConflictRow>>,
    /// The conflict that `conflict` has the rows of, and its version.
    drawn: RefCell<Option<(Rc<OpenConflict>, u32)>>,
    /// The file whose diff is on screen, to go back to the top when it is another one.
    shown: RefCell<Option<(PathBuf, Item)>>,
}

impl View {
    pub fn new(window: &MainWindow) -> Self {
        let view = Self {
            sidebar: Rc::default(),
            sidebar_row: Cell::default(),
            branches: Rc::default(),
            changes: Rc::default(),
            history: Rc::default(),
            toasts: Rc::default(),
            folders: Rc::default(),
            hidden: Rc::default(),
            group: Rc::default(),
            palette: Rc::default(),
            suggestions: Rc::default(),
            diff: Rc::default(),
            hunks: Rc::default(),
            review: Rc::default(),
            comments: Rc::default(),
            points: Rc::default(),
            agents: Rc::default(),
            conflict: Rc::default(),
            drawn: RefCell::default(),
            shown: RefCell::default(),
        };
        window.global::<Sidebar>().set_rows(ModelRc::from(view.sidebar.clone()));
        window.global::<Branches>().set_rows(ModelRc::from(view.branches.clone()));
        window.global::<Changes>().set_rows(ModelRc::from(view.changes.clone()));
        window.global::<Commit>().set_history(ModelRc::from(view.history.clone()));
        window.global::<Toasts>().set_rows(ModelRc::from(view.toasts.clone()));
        window.global::<Preferences>().set_folders(ModelRc::from(view.folders.clone()));
        window.global::<Preferences>().set_hidden(ModelRc::from(view.hidden.clone()));
        window.global::<Group>().set_rows(ModelRc::from(view.group.clone()));
        window.global::<Group>().set_suggestions(ModelRc::from(view.suggestions.clone()));
        window.global::<Palette>().set_rows(ModelRc::from(view.palette.clone()));
        window.global::<Conflict>().set_rows(ModelRc::from(view.conflict.clone()));
        window.global::<Diff>().set_rows(ModelRc::from(view.diff.clone()));
        window.global::<Diff>().set_hunks(ModelRc::from(view.hunks.clone()));
        window.global::<Review>().set_rows(ModelRc::from(view.review.clone()));
        window.global::<Comments>().set_rows(ModelRc::from(view.comments.clone()));
        window.global::<RestorePoints>().set_rows(ModelRc::from(view.points.clone()));
        window.global::<Preferences>().set_agents(ModelRc::from(view.agents.clone()));
        view
    }

    pub fn render(&self, app: &App) {
        let Some(window) = app.window.upgrade() else { return };
        window.global::<Theme>().set_code_size(app.settings.borrow().code_font_size);
        self.render_settings(app, &window);
        self.render_sidebar(app, &window);
        self.render_group(app, &window);
        self.render_palette(app, &window);
        self.render_messages(app, &window);
        self.render_points(app, &window);
        let repo = app.selected_repo();
        render_repo(app, repo.as_deref(), &window);
        self.render_branches(app, repo.as_deref(), &window);
        if let Some(repo) = repo {
            let shared = app.shared_files(&repo);
            self.render_changes(&repo, &shared, &window);
            self.render_review(&repo, &shared, &window);
            self.render_comments(&repo, &window);
            self.render_commit(app, &repo, &window);
            self.render_diff(&repo, &window);
            self.render_conflict(&repo, &window);
        } else {
            sync(&self.comments, Vec::new());
            sync(&self.review, Vec::new());
            self.draw_conflict(None);
            self.diff.show(None, Selection::default());
        }
    }

    // MARK: Settings

    fn render_settings(&self, app: &App, window: &MainWindow) {
        let (ui, settings) = (window.global::<Preferences>(), app.settings.borrow());
        let paths = |paths: &[String]| paths.iter().map(|path| shown_path(path).into()).collect();
        sync(&self.folders, paths(&settings.root_folders));
        sync(&self.hidden, paths(&settings.hidden_repos));
        ui.set_protected(settings.protected_text().into());
        ui.set_merge_source(settings.merge_source_branch.as_str().into());
        ui.set_fetch_before_merge(settings.fetch_before_merge);
        ui.set_in_tray(settings.show_menu_bar_extra);
        ui.set_has_menu_bar(cfg!(target_os = "macos"));
        ui.set_auto_fetch(settings.auto_fetch_minutes as i32);
        let name = |app: &Option<openers::App>| app.as_ref().map_or("–", |app| &app.name).into();
        ui.set_editor(name(&app.editor.borrow()));
        ui.set_terminal(name(&app.terminal.borrow()));
        ui.set_check_for_updates(settings.check_for_updates);
        ui.set_show_pull_requests(settings.show_pull_requests);
        let connections = app.connections.borrow();
        let row = |agent: Agent| AgentRow {
            id: agent.id().into(),
            name: agent.name().into(),
            connection: match connections.get(&agent).copied().unwrap_or_default() {
                Connection::Absent => AgentConnection::Absent,
                Connection::Disconnected => AgentConnection::Disconnected,
                Connection::Connected => AgentConnection::Connected,
                Connection::Outdated => AgentConnection::Outdated,
            },
        };
        sync(&self.agents, Agent::ALL.into_iter().map(row).collect());
        ui.set_custom_editor(settings.editor_app_path.is_some());
        ui.set_custom_terminal(settings.terminal_app_path.is_some());
    }

    // MARK: Sidebar

    fn render_sidebar(&self, app: &App, window: &MainWindow) {
        let header = |kind, name: &str| SidebarRow { kind, name: name.into(), ..Default::default() };
        let mut rows = Vec::new();
        let repos = app.repos.borrow();
        if app.filter.borrow().trim().is_empty() {
            // What waits for the user goes first, and what waits for a permission before the rest.
            let state = |repo: &Rc<RepoModel>| app.agent_in(repo).map(|session| session.state);
            for wanted in [State::Waiting, State::Finished] {
                for repo in repos.iter().filter(|repo| state(repo) == Some(wanted)) {
                    if rows.is_empty() {
                        rows.push(header(SidebarRowKind::YourTurn, ""));
                    }
                    let row = sidebar_row(app, repo, false);
                    // Away from its repository, a worktree says which one it is of.
                    let main = repo.main.borrow().clone().and_then(|main| app.repo(&main));
                    let name = match main {
                        Some(main) => format!("{} · {}", visible(&main.name), row.name).into(),
                        None => row.name.clone(),
                    };
                    rows.push(SidebarRow { turn: true, name, ..row });
                }
            }
            let settings = app.settings.borrow();
            let find = |path: &String| repos.iter().find(|repo| repo.path.as_os_str() == path.as_str());
            let favorites: Vec<&Rc<RepoModel>> = settings.favorites.iter().filter_map(find).collect();
            drop(settings);
            if !favorites.is_empty() {
                rows.push(header(SidebarRowKind::Favorites, ""));
                rows.extend(favorites.iter().map(|repo| sidebar_row(app, repo, false)));
            }
            // By group, ignoring case; those without a group go last.
            let mut sorted: Vec<&Rc<RepoModel>> = repos.iter().collect();
            sorted.sort_by_key(|repo| {
                let group = repo.group.borrow();
                (group.is_none(), group.as_ref().map(|group| group.to_lowercase()))
            });
            let mut last: Option<Option<String>> = None;
            for repo in sorted {
                let group = repo.group.borrow().clone();
                if last.as_ref() != Some(&group) {
                    rows.push(match &group {
                        Some(group) => {
                            let open = app.group.borrow();
                            let selected = open.as_ref().is_some_and(|open| open.name == *group);
                            let row = header(SidebarRowKind::Group, &visible(group));
                            SidebarRow { selected, id: group.into(), ..row }
                        }
                        None => header(SidebarRowKind::Other, ""),
                    });
                    last = Some(group);
                }
                rows.push(sidebar_row(app, repo, false));
            }
        } else {
            let found = app.search();
            rows.push(header(SidebarRowKind::Results, ""));
            if found.is_empty() {
                rows.push(header(SidebarRowKind::NoResults, ""));
            }
            rows.extend(found.iter().map(|repo| sidebar_row(app, repo, true)));
        }
        sync(&self.sidebar, rows);
        let sidebar = window.global::<Sidebar>();
        // A repository and its worktrees count as one.
        let families: BTreeSet<PathBuf> = repos.iter().map(|repo| repo.family()).collect();
        let with_changes: BTreeSet<PathBuf> =
            repos.iter().filter(|repo| repo.change_count() > 0).map(|repo| repo.family()).collect();
        sidebar.set_repositories(families.len() as i32);
        sidebar.set_with_changes(with_changes.len() as i32);
        sidebar.set_new_version(app.new_version().unwrap_or_default().into());
        sidebar.set_scanning(app.is_scanning.get());
    }

    /// Selects the repository `step` rows away in the sidebar, and returns its row. A favorite is in two rows: it goes on
    /// from the one where it was.
    fn move_in_sidebar(&self, app: &Rc<App>, step: i32) -> i32 {
        let rows: Vec<(usize, SidebarRow)> =
            self.sidebar.iter().enumerate().filter(|(_, row)| row.kind == SidebarRowKind::Repository).collect();
        let is_last = |(index, row): &(usize, SidebarRow)| row.selected && *index == self.sidebar_row.get();
        let current = rows.iter().position(is_last).or_else(|| rows.iter().position(|(_, row)| row.selected));
        let next = match current {
            Some(index) => index.saturating_add_signed(step as isize).min(rows.len() - 1),
            None => 0,
        };
        let Some((index, row)) = rows.get(next) else { return 0 };
        self.sidebar_row.set(*index);
        app.select(Some(PathBuf::from(row.id.as_str())));
        *index as i32
    }

    // MARK: Group

    fn render_group(&self, app: &App, window: &MainWindow) {
        let ui = window.global::<Group>();
        let Some(group) = app.group.borrow().clone() else {
            sync(&self.group, Vec::new());
            sync(&self.suggestions, Vec::new());
            return;
        };
        let repos = app.repos_in(&group.name);
        let common = common_branch(&repos);
        let (picked, results) = (group.picked.borrow(), group.results.borrow());
        let row = |repo: &Rc<RepoModel>| {
            let (state, result) = results.get(&repo.path).cloned().unwrap_or_default();
            GroupRow {
                repo: sidebar_row(app, repo, false),
                common: common.is_some() && repo.head().branch == common,
                picked: picked.contains(&repo.path),
                state,
                result,
            }
        };
        sync(&self.group, repos.iter().map(row).collect());
        sync(&self.suggestions, group.suggestions(&repos).into_iter().map(SharedString::from).collect());
        let count = |test: &dyn Fn(&RepoModel) -> bool| repos.iter().filter(|repo| test(repo)).count() as i32;
        ui.set_name(visible(&group.name).into());
        ui.set_with_changes(count(&|repo| repo.change_count() > 0));
        ui.set_to_push(count(&|repo| repo.head().ahead > 0));
        ui.set_to_pull(count(&|repo| repo.head().behind > 0));
        ui.set_on_common(count(&|repo| common.is_some() && repo.head().branch == common));
        ui.set_common_branch(common.as_deref().unwrap_or_default().into());
        ui.set_target(group.target.borrow().as_str().into());
        ui.set_picked(picked.len() as i32);
        ui.set_running(group.running.get());
        ui.set_has_results(!results.is_empty());
    }

    fn render_palette(&self, app: &App, window: &MainWindow) {
        let palette = app.palette.borrow();
        let rows = palette.iter().flat_map(|palette| {
            palette.items.iter().enumerate().map(|(index, item)| PaletteRow {
                icon: item.icon,
                title: item.title.clone(),
                subtitle: item.subtitle.clone(),
                highlighted: index == palette.highlighted,
            })
        });
        sync(&self.palette, rows.collect());
        window.global::<Palette>().set_open(palette.is_some());
    }

    // MARK: Branches

    fn render_branches(&self, app: &App, repo: Option<&RepoModel>, window: &MainWindow) {
        let ui = window.global::<Branches>();
        let found = repo.and_then(|repo| Some((repo, app.found_branches(repo)?)));
        let panel = app.branches.borrow();
        let (Some((repo, found)), Some(panel)) = (found, &*panel) else {
            ui.set_purpose(BranchPurpose::None);
            sync(&self.branches, Vec::new());
            return;
        };
        let row = |branch: &Branch| {
            let (age_unit, age) = branch.last_commit.map_or((AgeUnit::None, 0), age);
            BranchRow {
                kind: BranchRowKind::Branch,
                id: branch.reference.as_str().into(),
                name: visible(&branch.name).into(),
                subject: visible(&branch.subject).into(),
                age,
                age_unit,
                ahead: branch.ahead as i32,
                behind: branch.behind as i32,
                upstream_gone: branch.upstream_gone,
                remote: branch.is_remote(),
                current: branch.is_current,
                protected: app.settings.borrow().is_protected(branch.local_name()),
                highlighted: matches!(&panel.highlighted, Some(Choice::Branch(id)) if *id == branch.reference),
            }
        };
        let mut rows = Vec::new();
        for (kind, branches) in [(BranchRowKind::Local, &found.local), (BranchRowKind::Remote, &found.remote)] {
            if !branches.is_empty() {
                rows.push(BranchRow { kind, ..Default::default() });
                rows.extend(branches.iter().map(row));
            }
        }
        rows.extend(found.all.iter().map(row));
        ui.set_found(!rows.is_empty());
        let mut create = |kind, choice| {
            let highlighted = panel.highlighted == Some(choice);
            rows.push(BranchRow { kind, highlighted, ..Default::default() });
        };
        if found.new.is_some() {
            create(BranchRowKind::Create, Choice::Create);
            if found.base.is_some() {
                create(BranchRowKind::CreateFromBase, Choice::CreateFromBase);
            }
        }
        ui.set_can_accept(rows.iter().any(|row| row.highlighted));
        sync(&self.branches, rows);
        ui.set_loading(!repo.branches_loaded.get());
        ui.set_empty(repo.branches.borrow().is_empty());
        ui.set_problem(found.problem.unwrap_or_default());
        ui.set_new_name(found.new.unwrap_or_default().into());
        ui.set_base(found.base.unwrap_or_default().into());
        ui.set_purpose(panel.purpose);
    }

    fn branch_choice(&self, row: i32) -> Option<Choice> {
        let row = self.branches.row_data(usize::try_from(row).ok()?)?;
        match row.kind {
            BranchRowKind::Local | BranchRowKind::Remote => None,
            BranchRowKind::Branch => Some(Choice::Branch(row.id.into())),
            BranchRowKind::Create => Some(Choice::Create),
            BranchRowKind::CreateFromBase => Some(Choice::CreateFromBase),
        }
    }

    // MARK: Changes

    fn render_changes(&self, repo: &RepoModel, shared: &BTreeMap<String, Vec<String>>, window: &MainWindow) {
        let status = repo.status();
        let selected = repo.selected.borrow();
        let is_selected =
            |path: &str, staged: bool| selected.items.iter().any(|item| item.staged == staged && item.path == path);
        let (conflicts, staged, unstaged) =
            (status.conflicted().count(), status.staged().count(), status.unstaged().count());
        let mut rows = Vec::new();
        let mut section = |kind, count: usize, files: &mut dyn Iterator<Item = ChangeRow>| {
            rows.push(ChangeRow { kind, count: count as i32, ..Default::default() });
            if count == 0 {
                rows.push(ChangeRow { kind: ChangeRowKind::NothingStaged, ..Default::default() });
            }
            rows.extend(files.take(MAX_ROWS));
            if count > MAX_ROWS {
                let kind = ChangeRowKind::More;
                rows.push(ChangeRow { kind, count: (count - MAX_ROWS) as i32, ..Default::default() });
            }
        };
        if conflicts > 0 {
            let row = |change| {
                file_row(change, ChangeKind::Conflicted, StageState::Conflicted, is_selected(&change.path, false))
            };
            section(ChangeRowKind::Conflicts, conflicts, &mut status.conflicted().map(row));
        }
        if !status.is_clean() {
            let row = |change: &FileChange| {
                let kind = change.staged.unwrap_or(ChangeKind::Modified);
                file_row(change, kind, StageState::Staged, is_selected(&change.path, true))
            };
            section(ChangeRowKind::Staged, staged, &mut status.staged().map(row));
        }
        if unstaged > 0 {
            let row = |change: &FileChange| {
                let state = if change.is_partially_staged() { StageState::Partial } else { StageState::Unstaged };
                let kind = change.unstaged.unwrap_or(ChangeKind::Modified);
                file_row(change, kind, state, is_selected(&change.path, false))
            };
            section(ChangeRowKind::Unstaged, unstaged, &mut status.unstaged().map(row));
        }
        for row in rows.iter_mut().filter(|row| row.kind == ChangeRowKind::File) {
            row.shared = shared_with(shared, &row.path);
        }
        sync(&self.changes, rows);

        let count = selected.items.len();
        drop(selected);
        let chosen = repo.selected_changes();
        let changes = window.global::<Changes>();
        changes.set_selected(count as i32);
        changes.set_conflicts(conflicts as i32);
        changes.set_staged(staged as i32);
        changes.set_unstaged(unstaged as i32);
        changes.set_total(status.changes.len() as i32);
        // Of what is on the list: the review has files that are already committed.
        let is_listed =
            |path: &String| repo.reviewing.get() || status.changes.iter().any(|change| change.path == *path);
        let listed: Vec<&Vec<String>> =
            shared.iter().filter(|(path, _)| is_listed(path)).map(|(_, names)| names).collect();
        let names: BTreeSet<&str> = listed.iter().flat_map(|names| names.iter().map(String::as_str)).collect();
        changes.set_shared(listed.len() as i32);
        changes.set_shared_with(names.into_iter().collect::<Vec<_>>().join(", ").into());
        let any = |wanted: bool| chosen.iter().any(|(change, staged)| *staged == wanted && !change.is_conflicted());
        changes.set_can_stage(any(false));
        changes.set_can_unstage(any(true));
        changes.set_can_discard(any(false));
        let conflict = match chosen.as_slice() {
            [(change, _)] if change.is_conflicted() => Some(change.conflict),
            _ => None,
        };
        changes.set_one_conflict(conflict.is_some());
        let conflict = conflict.flatten();
        let exists =
            |ours: bool| conflict.is_none_or(|kind| if ours { kind.ours_exists() } else { kind.theirs_exists() });
        changes.set_mine_exists(exists(!repo.is_rebase()));
        changes.set_incoming_exists(exists(repo.is_rebase()));
    }

    /// The file in a row of the changes list.
    fn item(&self, row: i32) -> Option<Item> {
        let row = self.changes.row_data(usize::try_from(row).ok()?)?;
        let staged = row.state == StageState::Staged;
        (row.kind == ChangeRowKind::File).then(|| Item { path: row.path.into(), staged })
    }

    fn row_of(&self, item: &Item) -> i32 {
        let is_item = |row: &ChangeRow| {
            row.kind == ChangeRowKind::File && row.path == item.path && (row.state == StageState::Staged) == item.staged
        };
        self.changes.iter().position(|row| is_item(&row)).map_or(-1, |index| index as i32)
    }

    // MARK: Review

    fn render_review(&self, repo: &RepoModel, shared: &BTreeMap<String, Vec<String>>, window: &MainWindow) {
        let ui = window.global::<Review>();
        ui.set_open(repo.reviewing.get());
        let review = repo.review.borrow().clone().filter(|_| repo.reviewing.get());
        ui.set_loading(review.is_none());
        ui.set_error(repo.review_error.borrow().as_deref().unwrap_or_default().into());
        ui.set_base(visible(&repo.review_base.borrow()).into());
        let review = review.unwrap_or_default();
        let state = |reviewed: Reviewed| match reviewed {
            Reviewed::No => ReviewState::No,
            Reviewed::Yes => ReviewState::Yes,
            Reviewed::Changed => ReviewState::Changed,
        };
        let selected = repo.review_selected.borrow();
        let row = |file: &giteneitor_core::ReviewFile| {
            let kind = file.change.unstaged.unwrap_or(ChangeKind::Modified);
            let row = file_row(&file.change, kind, StageState::Unstaged, false);
            ReviewRow {
                shared: shared_with(shared, &row.path),
                selected: selected.as_ref() == Some(&file.change.path),
                path: row.path,
                name: row.name,
                folder: row.folder,
                original: row.original,
                status: row.status,
                reviewed: state(file.reviewed),
            }
        };
        sync(&self.review, review.files.iter().take(MAX_ROWS).map(row).collect());
        drop(selected);
        ui.set_total(review.files.len() as i32);
        ui.set_reviewed(review.files.iter().filter(|file| file.reviewed == Reviewed::Yes).count() as i32);
        ui.set_commits(review.commits as i32);
        ui.set_file(repo.reviewed_file().map_or(ReviewState::No, |file| state(file.reviewed)));
        ui.set_since_review(repo.shows_since_review());
    }

    fn reviewed_path(&self, row: i32) -> Option<String> {
        Some(self.review.row_data(usize::try_from(row).ok()?)?.path.into())
    }

    fn render_comments(&self, repo: &RepoModel, window: &MainWindow) {
        let ui = window.global::<Comments>();
        let (comments, answers) = (repo.comments.borrow(), repo.answers.borrow());
        let row = |comment: &crate::agents::Comment| {
            let answer = answers.get(&comment.id);
            CommentRow {
                id: comment.id.as_str().into(),
                place: App::place_text(comment).into(),
                text: comment.text.as_str().into(),
                state: match answer {
                    Some(answer) if answer.resolved => CommentState::Resolved,
                    Some(answer) if answer.delivered => CommentState::Delivered,
                    _ if comment.sent => CommentState::Sent,
                    _ => CommentState::Draft,
                },
                answer: answer.map(|answer| answer.text.as_str().into()).unwrap_or_default(),
            }
        };
        sync(&self.comments, comments.iter().map(row).collect());
        ui.set_count(comments.len() as i32);
        ui.set_drafts(comments.iter().filter(|comment| !comment.sent).count() as i32);
        let composing = repo.composing.borrow();
        ui.set_place(composing.as_ref().map(App::place_text).unwrap_or_default().into());
        ui.set_composing(composing.is_some());
    }

    fn render_points(&self, app: &App, window: &MainWindow) {
        let ui = window.global::<RestorePoints>();
        let open = app.points.borrow();
        let points = open.iter().flat_map(|open| &open.points);
        let row = |point: &giteneitor_core::RestorePoint| {
            let (age_unit, age) = age(point.created);
            PointRow {
                reason: match point.reason {
                    Reason::Manual => RestoreReason::Manual,
                    Reason::Discard => RestoreReason::Discard,
                    Reason::Abort => RestoreReason::Abort,
                    Reason::RemoveWorktree => RestoreReason::RemoveWorktree,
                    Reason::Restore => RestoreReason::Restore,
                },
                age,
                age_unit,
                files: point.files as i32,
                example: visible(&point.example).into(),
                branch: visible(point.branch.as_deref().unwrap_or_default()).into(),
            }
        };
        sync(&self.points, points.map(row).collect());
        ui.set_loading(open.as_ref().is_some_and(|open| open.is_loading));
        ui.set_open(open.is_some());
    }

    // MARK: Commit

    fn render_commit(&self, app: &App, repo: &RepoModel, window: &MainWindow) {
        let commit = window.global::<Commit>();
        let message = repo.message.borrow();
        // Setting it moves the cursor, so only when it is not what the user just typed.
        if commit.get_message() != message.as_str() {
            commit.set_message(message.as_str().into());
        }
        commit.set_first_line(message.lines().next().map_or(0, |line| line.chars().count()) as i32);
        drop(message);
        commit.set_can_commit(repo.can_commit());
        commit.set_can_push(repo.can_commit_and_push());
        let title = |message: &String| {
            let line = message.lines().next().unwrap_or_default();
            let cut: String = line.chars().take(80).collect();
            SharedString::from(if cut.len() < line.len() { cut + "…" } else { cut })
        };
        sync(&self.history, app.settings.borrow().commit_history.iter().take(15).map(title).collect());
    }

    // MARK: Diff

    fn render_diff(&self, repo: &RepoModel, window: &MainWindow) {
        let diff = window.global::<Diff>();
        let selected = repo.shown_change();
        let loaded = repo.loaded_diff();
        let detail = match (&selected, &*repo.diff.borrow()) {
            (None, _) if !repo.reviewing.get() && repo.selected.borrow().items.len() > 1 => Detail::SeveralFiles,
            (None, _) => Detail::Nothing,
            (Some((change, _)), _) if change.is_directory() => Detail::NestedRepository,
            (_, DiffState::Conflict(_) | DiffState::WholeConflict) => Detail::Conflict,
            (_, DiffState::Error(error)) => {
                diff.set_error(error.into());
                Detail::Error
            }
            (_, DiffState::Nothing | DiffState::Loading) => Detail::Loading,
            (Some((change, staged)), DiffState::Loaded(loaded)) => detail_of(loaded, change, *staged),
        };
        if let Some((change, staged)) = &selected {
            let folder = folder_of(change.path.trim_end_matches('/'));
            diff.set_folder(if folder.is_empty() { "".into() } else { format!("{}/", visible(folder)).into() });
            diff.set_name(visible(change.file_name()).into());
            diff.set_original(visible(change.original_path.as_deref().unwrap_or_default()).into());
            let kind = if *staged { change.staged } else { change.unstaged };
            diff.set_status(file_status(kind.unwrap_or(ChangeKind::Modified)));
            diff.set_staged(*staged);
        }
        let document = loaded.as_ref().map(|loaded| loaded.document.clone());
        if let (Some(loaded), Some(document)) = (&loaded, &document) {
            diff.set_additions(document.additions as i32);
            diff.set_deletions(document.deletions as i32);
            diff.set_old_mode(document.old_mode.as_deref().unwrap_or_default().into());
            diff.set_new_mode(document.new_mode.as_deref().unwrap_or_default().into());
            diff.set_row_count(document.lines.len() as i32);
            diff.set_columns(document.columns as i32);
            diff.set_digits(document.max_number().to_string().len().max(3) as i32);
            diff.set_size(loaded.size.map(file_size).unwrap_or_default().into());
        } else {
            diff.set_additions(0);
            diff.set_deletions(0);
            diff.set_old_mode("".into());
            diff.set_new_mode("".into());
        }
        let is_image = detail == Detail::Image;
        let detail = match loaded.as_ref().and_then(|loaded| loaded.image.as_ref()).filter(|_| is_image) {
            Some(file) => match slint::Image::load_from_path(file) {
                Ok(image) => {
                    diff.set_image(image);
                    Detail::Image
                }
                Err(_) => Detail::Binary,
            },
            None => {
                diff.set_image(slint::Image::default());
                detail
            }
        };
        diff.set_detail(detail);

        // Loading the same file again keeps the position; another file starts at the top.
        let shown = loaded.as_ref().map(|loaded| (repo.path.clone(), loaded.item.clone()));
        if shown.is_some() && *self.shown.borrow() != shown {
            diff.set_scroll_x(0.0);
            diff.set_scroll_y(0.0);
            *self.shown.borrow_mut() = shown;
        }
        // A new, deleted or renamed file goes whole. In a review, part of the block may be committed.
        let kind = selected.as_ref().and_then(|(change, staged)| if *staged { change.staged } else { change.unstaged });
        let has_actions = kind == Some(ChangeKind::Modified) && !repo.reviewing.get();
        diff.set_hunk_actions(match &selected {
            Some((_, staged)) if has_actions => {
                if *staged {
                    HunkActions::Staged
                } else {
                    HunkActions::Unstaged
                }
            }
            _ => HunkActions::None,
        });
        let selection = loaded.map(|loaded| loaded.selection.get()).unwrap_or_default();
        let document = document.filter(|_| detail == Detail::Lines);
        let hunks = document.iter().flat_map(|document| document.hunks().take(MAX_HUNKS)).map(|line| line as i32);
        sync(&self.hunks, hunks.filter(|_| has_actions).collect());
        if self.diff.show(document.clone(), selection) && diff.get_finding() {
            let found = document.map_or(0, |document| document.find(&diff.get_find_text()).len());
            diff.set_found_count(found as i32);
            diff.set_found_index(0);
        }
        self.mark_comments(repo, &diff);
    }

    /// Marks the lines with comments, and goes to those of the one that was clicked.
    fn mark_comments(&self, repo: &RepoModel, diff: &Diff) {
        let (Some(document), Some((change, _))) = (self.diff.document.borrow().clone(), repo.shown_change()) else {
            return self.diff.mark(HashSet::new());
        };
        let comments = repo.comments.borrow();
        let here = comments.iter().filter(|comment| comment.path == change.path);
        self.diff.mark(here.flat_map(|comment| document.lines_of(comment)).collect());
        let wanted = repo.wanted_line.borrow_mut().take_if(|wanted| wanted.path == change.path);
        if let Some(line) = wanted.and_then(|wanted| document.lines_of(&wanted).next()) {
            diff.set_found_line(line as i32);
            diff.set_found_column(0);
            diff.set_found_changes(diff.get_found_changes() + 1);
        }
    }

    /// Selects the text that is looked for: the next one (1), the previous one (-1), or, while it is typed (0), the first
    /// one from the selection on. After the last one comes the first.
    fn find(&self, loaded: &LoadedDiff, step: i32, diff: &Diff) {
        let found = loaded.document.find(&diff.get_find_text());
        diff.set_found_count(found.len() as i32);
        let from = loaded.selection.get().range().0;
        let index = match step {
            0 => found.iter().position(|found| found.anchor >= from),
            1 => found.iter().position(|found| found.anchor > from),
            _ => found.iter().rposition(|found| found.anchor < from).or(found.len().checked_sub(1)),
        };
        let Some(selection) = found.get(index.unwrap_or(0)).copied() else {
            diff.set_found_index(0);
            return;
        };
        diff.set_found_index(index.unwrap_or(0) as i32 + 1);
        loaded.selection.set(selection);
        self.diff.show(Some(loaded.document.clone()), selection);
        let line = &loaded.document.lines[selection.anchor.line].text;
        diff.set_found_line(selection.anchor.line as i32);
        diff.set_found_column(width(&line[..selection.anchor.byte]) as i32);
        diff.set_found_changes(diff.get_found_changes() + 1);
    }

    // MARK: Conflicts

    fn render_conflict(&self, repo: &RepoModel, window: &MainWindow) {
        let ui = window.global::<Conflict>();
        let conflict = repo.open_conflict();
        ui.set_blocks(conflict.as_ref().map_or(0, |conflict| conflict.count()) as i32);
        ui.set_chosen(conflict.as_ref().map_or(0, |conflict| conflict.chosen()) as i32);
        let kind = repo.selected_change().and_then(|(change, _)| change.conflict);
        ui.set_note(match kind {
            Some(ConflictKind::BothDeleted) => ConflictNote::BothDeleted,
            Some(kind @ (ConflictKind::DeletedByUs | ConflictKind::DeletedByThem)) => {
                let by_me = (kind == ConflictKind::DeletedByUs) != repo.is_rebase();
                if by_me { ConflictNote::DeletedByMine } else { ConflictNote::DeletedByIncoming }
            }
            _ => ConflictNote::NoText,
        });
        if self.draw_conflict(conflict) {
            ui.set_scroll_y(0.0);
        }
    }

    /// Makes the rows again only if there is something new in them. `true` if it is another file.
    fn draw_conflict(&self, conflict: Option<Rc<OpenConflict>>) -> bool {
        let next = conflict.map(|conflict| (conflict.clone(), conflict.version()));
        let mut drawn = self.drawn.borrow_mut();
        let (is_same_file, is_same) = match (&*drawn, &next) {
            (Some((old, before)), Some((new, now))) => (Rc::ptr_eq(old, new), Rc::ptr_eq(old, new) && before == now),
            (None, None) => (true, true),
            _ => (false, false),
        };
        if !is_same {
            sync(&self.conflict, next.as_ref().map(|(conflict, _)| conflict.rows()).unwrap_or_default());
            *drawn = next;
        }
        !is_same_file
    }

    // MARK: Messages

    fn render_messages(&self, app: &App, window: &MainWindow) {
        let toasts = app.toasts.borrow();
        let row = |toast: &crate::app::Toast| ToastRow {
            id: toast.id,
            style: toast.style,
            message: toast.message.clone(),
            has_details: toast.details.is_some(),
            action: toast.action.as_ref().map(|(title, _)| title.clone()).unwrap_or_default(),
        };
        sync(&self.toasts, toasts.iter().map(row).collect());

        let dialog = window.global::<Dialog>();
        let open = app.question.borrow();
        if let Some(open) = &*open {
            /// Longer output (a hook that printed a whole build) is cut. It can be copied whole.
            const MAX_DETAILS: usize = 100_000;
            let question = &open.question;
            dialog.set_title(question.title.clone());
            dialog.set_message(question.message.clone());
            dialog.set_details(match question.details.char_indices().nth(MAX_DETAILS) {
                Some((end, _)) => format!("{}\n…", &question.details[..end]).into(),
                None => question.details.clone(),
            });
            dialog.set_confirm(question.confirm.clone());
            dialog.set_destructive(question.destructive);
            dialog.set_alternative(question.alternative.clone());
            let is_text = question.confirm.is_empty();
            dialog
                .set_cancel(app.text(|strings| if is_text { strings.invoke_close() } else { strings.invoke_cancel() }));
        }
        dialog.set_open(open.is_some());
    }

    pub fn copy(&self, app: &App, text: &str) {
        if let Some(window) = app.window.upgrade() {
            let clipboard = window.global::<ClipboardState>();
            clipboard.set_text(text.into());
            clipboard.set_version(clipboard.get_version().wrapping_add(1));
        }
    }
}

fn render_repo(app: &App, repo: Option<&RepoModel>, window: &MainWindow) {
    let ui = window.global::<Repo>();
    let name = |app: &RefCell<Option<crate::openers::App>>, default: &str| {
        SharedString::from(app.borrow().as_ref().map_or(default, |app| &app.name))
    };
    ui.set_editor(name(&app.editor, "Editor"));
    ui.set_terminal(name(&app.terminal, "Terminal"));
    let Some(repo) = repo else {
        let is_empty = app.repos.borrow().is_empty() && !app.is_scanning.get();
        ui.set_page(if app.group.borrow().is_some() {
            Page::Group
        } else if is_empty {
            Page::NoRepositories
        } else {
            Page::Empty
        });
        return;
    };
    let head = repo.head();
    let has_status = repo.status.borrow().is_some();
    let error = repo.error.borrow().clone();
    let has_failed = error.is_some() && (!has_status || !repo.path.exists());
    let programs = repo.programs.borrow();
    ui.set_programs(programs.iter().map(|program| visible(program)).collect::<Vec<_>>().join("\n").into());
    ui.set_page(if !programs.is_empty() {
        Page::Permission
    } else if has_failed {
        Page::Error
    } else if !has_status {
        Page::Loading
    } else if repo.status().is_clean() && repo.operation.get().is_none() && !repo.reviewing.get() {
        Page::Clean
    } else {
        Page::Changes
    });
    ui.set_error(error.unwrap_or_default().into());
    ui.set_name(visible(&repo.name).into());
    ui.set_group(visible(repo.group.borrow().as_deref().unwrap_or_default()).into());
    ui.set_activity(repo.activity.get());
    ui.set_operation(match repo.operation.get() {
        None => Operation::None,
        Some(GitOperation::Merge) => Operation::Merge,
        Some(GitOperation::Rebase) => Operation::Rebase,
        Some(GitOperation::CherryPick) => Operation::CherryPick,
        Some(GitOperation::Revert) => Operation::Revert,
        Some(GitOperation::ApplyMailbox) => Operation::ApplyMailbox,
    });
    ui.set_branch(visible(&head.branch.unwrap_or_default()).into());
    ui.set_protected(repo.is_on_protected_branch());
    ui.set_upstream(visible(&head.upstream.unwrap_or_default()).into());
    ui.set_upstream_gone(head.upstream_gone);
    ui.set_has_commits(head.commit.is_some());
    ui.set_ahead(head.ahead as i32);
    ui.set_behind(head.behind as i32);
    ui.set_can_pull(repo.can_pull());
    ui.set_can_push(repo.can_push());
    ui.set_publishes(repo.push_publishes());
    ui.set_can_merge(repo.can_merge());
    ui.set_can_review(repo.can_review());
    ui.set_worktree(repo.is_worktree());
    let found = repo.pull_request.borrow();
    ui.set_pull_request(found.as_ref().map_or(PullRequestState::None, |found| found.state));
    ui.set_checks(found.as_ref().map_or(ChecksState::None, |found| found.checks));
    ui.set_pull_request_number(found.as_ref().map_or(0, |found| found.number));
    ui.set_pull_request_title(found.as_ref().map(|found| visible(&found.title)).unwrap_or_default().into());
    ui.set_can_create_pull_request(repo.pull_request_url().is_some());
    ui.set_hosting(repo.hosting().map_or("", |hosting| hosting.name()).into());
}

fn sidebar_row(app: &App, repo: &RepoModel, with_group: bool) -> SidebarRow {
    let head = repo.head();
    let error = repo.error.borrow();
    let icon = if error.is_some() {
        BranchIcon::Error
    } else if repo.status.borrow().is_none() {
        BranchIcon::None
    } else if repo.operation.get().is_some() {
        BranchIcon::Operation
    } else if head.branch.is_none() {
        BranchIcon::Detached
    } else if repo.is_on_protected_branch() {
        BranchIcon::Protected
    } else {
        BranchIcon::Branch
    };
    let agent = app.agent_in(repo);
    SidebarRow {
        kind: SidebarRowKind::Repository,
        id: repo.path.to_string_lossy().as_ref().into(),
        name: visible(&repo.name).into(),
        group: visible(repo.group.borrow().as_deref().filter(|_| with_group).unwrap_or_default()).into(),
        detail: visible(
            error.as_deref().or(head.branch.as_deref()).unwrap_or_default().lines().next().unwrap_or_default(),
        )
        .into(),
        icon,
        ahead: head.ahead as i32,
        behind: head.behind as i32,
        upstream_gone: head.upstream_gone,
        changes: repo.change_count() as i32,
        busy: repo.is_busy(),
        selected: app.is_selected(&repo.path),
        favorite: app.is_favorite(repo),
        can_pull: repo.can_pull(),
        worktree: repo.is_worktree(),
        turn: false,
        agent: agent.as_ref().map(|session| session.agent.name()).unwrap_or_default().into(),
        agent_state: agent.as_ref().map_or(AgentState::None, |session| match session.state {
            State::Working => AgentState::Working,
            State::Finished => AgentState::Finished,
            State::Waiting => AgentState::Waiting,
        }),
        agent_detail: agent.map(|session| visible(&session.detail)).unwrap_or_default().into(),
    }
}

fn shared_with(shared: &BTreeMap<String, Vec<String>>, path: &str) -> SharedString {
    shared.get(path).map(|names| names.join(", ")).unwrap_or_default().into()
}

fn file_status(kind: ChangeKind) -> FileStatus {
    match kind {
        ChangeKind::Modified => FileStatus::Modified,
        ChangeKind::Added => FileStatus::Added,
        ChangeKind::Deleted => FileStatus::Deleted,
        ChangeKind::Renamed => FileStatus::Renamed,
        ChangeKind::Copied => FileStatus::Copied,
        ChangeKind::TypeChanged => FileStatus::TypeChanged,
        ChangeKind::Untracked => FileStatus::Untracked,
        ChangeKind::Conflicted => FileStatus::Conflicted,
    }
}

fn file_row(change: &FileChange, kind: ChangeKind, state: StageState, selected: bool) -> ChangeRow {
    let is_moved = matches!(kind, ChangeKind::Renamed | ChangeKind::Copied);
    ChangeRow {
        kind: ChangeRowKind::File,
        count: 0,
        path: change.path.as_str().into(),
        name: visible(change.file_name()).into(),
        folder: visible(folder_of(change.path.trim_end_matches('/'))).into(),
        original: visible(change.original_path.as_deref().filter(|_| is_moved).unwrap_or_default()).into(),
        status: file_status(kind),
        state,
        selected,
        shared: SharedString::new(),
    }
}

fn detail_of(loaded: &LoadedDiff, change: &FileChange, staged: bool) -> Detail {
    let document = &loaded.document;
    let kind = if staged { change.staged } else { change.unstaged };
    if document.is_too_large {
        Detail::TooLarge
    } else if document.is_binary {
        if loaded.image.is_some() { Detail::Image } else { Detail::Binary }
    } else if document.is_mode_change_only {
        Detail::ModeOnly
    } else if document.lines.is_empty() {
        match kind {
            Some(ChangeKind::Renamed) => Detail::Renamed,
            Some(ChangeKind::Copied) => Detail::Copied,
            _ => Detail::NoContent,
        }
    } else if document.lines.len() > MAX_LINES && !loaded.show_all.get() {
        Detail::VeryLarge
    } else {
        Detail::Lines
    }
}

fn file_size(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.1} KB", bytes as f64 / 1e3),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

/// Gives the interface's events to the app.
pub fn connect(window: &MainWindow, app: &Rc<App>) {
    /// Registers a callback that receives the app, or the app and its selected repository.
    macro_rules! on {
        ($global:ident, $callback:ident, |$app:ident $(, $argument:ident)*| $body:expr) => {{
            let app = app.clone();
            $global::get(window).$callback(move |$($argument),*| {
                let $app = &app;
                $body
            });
        }};
    }
    on!(Actions, on_run, |app, action| app.run(action));

    on!(Sidebar, on_filter_edited, |app| {
        if let Some(window) = app.window.upgrade() {
            *app.filter.borrow_mut() = window.global::<Sidebar>().get_filter().into();
            app.changed();
        }
    });
    on!(Sidebar, on_select, |app, id| app.select(Some(PathBuf::from(id.as_str()))));
    on!(Sidebar, on_select_group, |app, name| app.select_group(&name));
    on!(Sidebar, on_move, |app, step| app.view.move_in_sidebar(app, step));
    on!(Sidebar, on_run, |app, id, action| app.run_in_sidebar(&PathBuf::from(id.as_str()), action));

    on!(Group, on_target_edited, |app| {
        if let (Some(window), Some(group)) = (app.window.upgrade(), &*app.group.borrow()) {
            *group.target.borrow_mut() = window.global::<Group>().get_target().into();
            app.changed();
        }
    });
    on!(Group, on_toggle, |app, id| {
        if let Some(group) = &*app.group.borrow() {
            group.toggle(&PathBuf::from(id.as_str()));
            app.changed();
        }
    });
    on!(Group, on_run, |app, action| app.run_in_group(action));

    on!(Palette, on_edited, |app| {
        if let Some(window) = app.window.upgrade() {
            app.search_palette(&window.global::<Palette>().get_query());
        }
    });
    on!(Palette, on_move, |app, step| app.move_in_palette(step));
    on!(Palette, on_accept, |app| app.accept_in_palette(None));
    on!(Palette, on_choose, |app, row| app.accept_in_palette(Some(row as usize)));
    on!(Palette, on_close, |app| app.close_palette());

    on!(Branches, on_edited, |app| {
        if let Some(window) = app.window.upgrade() {
            app.search_branches(&window.global::<Branches>().get_query());
        }
    });
    on!(Branches, on_choose, |app, row| {
        if let Some(choice) = app.view.branch_choice(row) {
            app.choose_branch(choice);
        }
    });
    on!(Branches, on_move, |app, step| {
        app.move_branch(step);
        // The list goes to the row now.
        app.view.render(app);
        app.view.branches.iter().position(|row| row.highlighted).map_or(0, |index| index as i32)
    });
    on!(Branches, on_accept, |app| {
        if let Some(window) = app.window.upgrade() {
            app.accept_branch(window.global::<Branches>().get_fetch_first());
        }
    });
    on!(Branches, on_close, |app| app.close_branches());

    on!(Changes, on_select, |app, row, extend, toggle| {
        if let (Some(repo), Some(item)) = (app.selected_repo(), app.view.item(row)) {
            repo.select(item, extend, toggle);
        }
    });
    on!(Changes, on_select_for_menu, |app, row| {
        if let (Some(repo), Some(item)) = (app.selected_repo(), app.view.item(row)) {
            let is_selected = repo.selected.borrow().items.contains(&item);
            if !is_selected {
                repo.select(item, false, false);
                // The menu opens now, with this file's options.
                app.view.render(app);
            }
        }
    });
    on!(Changes, on_select_all, |app| {
        if let Some(repo) = app.selected_repo() {
            repo.select_all();
        }
    });
    on!(Changes, on_toggle, |app, row| {
        if let (Some(repo), Some(item)) = (app.selected_repo(), app.view.item(row)) {
            app.toggle_files(&repo, vec![item]);
        }
    });
    on!(Changes, on_move, |app, step, extend| {
        let item = app.selected_repo().and_then(|repo| repo.move_selection(step, extend));
        item.map_or(-1, |item| app.view.row_of(&item))
    });
    on!(Changes, on_run, |app, action| app.run_on_files(action));

    on!(Commit, on_edited, |app| {
        if let (Some(repo), Some(window)) = (app.selected_repo(), app.window.upgrade()) {
            repo.set_message(window.global::<Commit>().get_message().into());
        }
    });
    on!(Commit, on_browse, |app, older| app.selected_repo().is_some_and(|repo| repo.browse_history(older)));
    on!(Commit, on_recall, |app, index| {
        let message = app.settings.borrow().commit_history.get(index as usize).cloned();
        if let (Some(repo), Some(message)) = (app.selected_repo(), message) {
            repo.set_message(message);
        }
    });

    let with_diff = |action: fn(&LoadedDiff, i32, f32, bool)| {
        let app = app.clone();
        move |line: i32, column: f32, extend: bool| {
            if let Some(loaded) = app.selected_repo().and_then(|repo| repo.loaded_diff()) {
                action(&loaded, line, column, extend);
                app.view.diff.show(Some(loaded.document.clone()), loaded.selection.get());
            }
        }
    };
    let press = with_diff(|loaded, line, column, extend| {
        let focus = loaded.document.position(line, column);
        let anchor = if extend { loaded.selection.get().anchor } else { focus };
        loaded.selection.set(Selection { anchor, focus });
    });
    let drag = with_diff(|loaded, line, column, _| {
        let focus = loaded.document.position(line, column);
        loaded.selection.set(Selection { focus, ..loaded.selection.get() });
    });
    let select_word = with_diff(|loaded, line, column, _| {
        loaded.selection.set(loaded.document.word(loaded.document.position(line, column)));
    });
    let select_all = with_diff(|loaded, _, _, _| {
        loaded.selection.set(Selection { anchor: Default::default(), focus: loaded.document.end() });
    });
    let diff = window.global::<Diff>();
    diff.on_press(press);
    diff.on_drag(move |line, column| drag(line, column, false));
    diff.on_select_word(move |line, column| select_word(line, column, false));
    diff.on_select_all(move || select_all(0, 0.0, false));
    on!(Diff, on_copied_text, |app| {
        let loaded = app.selected_repo().and_then(|repo| repo.loaded_diff());
        loaded.map(|loaded| loaded.document.selected_text(&loaded.selection.get())).unwrap_or_default().into()
    });
    on!(Diff, on_find, |app, step| {
        let loaded = app.selected_repo().and_then(|repo| repo.loaded_diff());
        if let (Some(loaded), Some(window)) = (loaded, app.window.upgrade()) {
            app.view.find(&loaded, step, &window.global::<Diff>());
        }
    });
    on!(Diff, on_show_anyway, |app| {
        if let Some(loaded) = app.selected_repo().and_then(|repo| repo.loaded_diff()) {
            loaded.show_all.set(true);
            app.changed();
        }
    });

    on!(Diff, on_select_line, |app, line, extend| {
        if let Some(loaded) = app.selected_repo().and_then(|repo| repo.loaded_diff()) {
            let document = &loaded.document;
            let start = document.position(line, 0.0);
            let selection = loaded.selection.get();
            // From the first line that was pressed, whole, to this one, up or down.
            let (first, last) = if extend { (selection.anchor.line, start.line) } else { (start.line, start.line) };
            let whole = |line: usize| document.lines.get(line).map_or(0, |line| line.text.len());
            let at = |line: usize, byte: usize| crate::document::Position { line, byte };
            loaded.selection.set(if last < first {
                Selection { anchor: at(first, whole(first)), focus: at(last, 0) }
            } else {
                Selection { anchor: at(first, 0), focus: at(last, whole(last)) }
            });
            app.view.diff.show(Some(document.clone()), loaded.selection.get());
        }
    });
    on!(Diff, on_run_hunk, |app, number, action| {
        if let Some(repo) = app.selected_repo() {
            let action = match action {
                HunkAction::Stage => GitHunkAction::Stage,
                HunkAction::Unstage => GitHunkAction::Unstage,
                HunkAction::Discard => GitHunkAction::Discard,
            };
            spawn(repo.act_on_hunk(number as usize, action));
        }
    });

    /// Acts on the selected repository.
    macro_rules! on_repo {
        ($global:ident, $callback:ident, |$app:ident, $repo:ident $(, $argument:ident)*| $body:expr) => {
            on!($global, $callback, |$app $(, $argument)*| {
                if let Some($repo) = $app.selected_repo() {
                    $body;
                }
            });
        };
    }
    on_repo!(Review, on_select, |app, repo, row| repo.select_review(app.view.reviewed_path(row)));
    on!(Review, on_move, |app, step| app.selected_repo().map_or(-1, |repo| repo.move_review(step)));
    on_repo!(Review, on_toggle, |app, repo, row| repo.toggle_reviewed(app.view.reviewed_path(row)));
    on_repo!(Review, on_mark_all, |_app, repo| repo.mark_all_reviewed());
    on_repo!(Review, on_show_since_review, |_app, repo, since| repo.show_since_review(since));

    /// Leaves a text in the box of the comments, ready to go on writing.
    fn write_comment(app: &App, text: &str) {
        if let Some(window) = app.window.upgrade() {
            let ui = window.global::<Comments>();
            ui.set_text(text.into());
            ui.set_requests(ui.get_requests() + 1);
        }
    }
    on_repo!(Comments, on_start, |app, repo| {
        let is_open = repo.composing.borrow().is_some();
        repo.start_comment();
        // Another place for what is already being written keeps the text.
        if !is_open && repo.composing.borrow().is_some() {
            write_comment(app, "");
        }
    });
    on_repo!(Comments, on_save, |app, repo| {
        if let Some(window) = app.window.upgrade() {
            repo.save_comment(&window.global::<Comments>().get_text());
        }
    });
    on_repo!(Comments, on_cancel, |_app, repo| repo.cancel_comment());
    on_repo!(Comments, on_show, |_app, repo, id| repo.show_comment(&id));
    on_repo!(Comments, on_edit, |app, repo, id| {
        if let Some(text) = repo.edit_comment(&id) {
            write_comment(app, &text);
        }
    });
    on_repo!(Comments, on_delete, |_app, repo, id| repo.delete_comment(&id));
    on_repo!(Comments, on_copy, |_app, repo| repo.copy_comments());
    on_repo!(Comments, on_send, |_app, repo| spawn(repo.send_comments()));
    on_repo!(Comments, on_clear, |_app, repo| spawn(repo.clear_comments()));

    on!(RestorePoints, on_restore, |app, row| app.restore_from_list(row as usize));
    on!(RestorePoints, on_save, |app| app.save_restore_point());
    on!(RestorePoints, on_close, |app| app.close_restore_points());

    on!(Preferences, on_opened, |app| {
        let app = app.clone();
        spawn(async move { app.load_connections().await });
    });
    on!(Preferences, on_connect, |app, agent, connects| {
        if let Some(agent) = Agent::from_id(&agent) {
            spawn(app.clone().connect_agent(agent, connects));
        }
    });
    on!(Preferences, on_set_check_for_updates, |app, check| {
        app.update_settings(|settings| settings.check_for_updates = check);
    });
    on!(Preferences, on_set_show_pull_requests, |app, show| {
        app.update_settings(|settings| settings.show_pull_requests = show);
        if let Some(repo) = app.selected_repo() {
            repo.load_pull_request();
        }
    });

    /// Changes the open conflict and draws it.
    macro_rules! on_conflict {
        ($callback:ident, |$conflict:ident $(, $argument:ident)*| $body:expr) => {
            on!(Conflict, $callback, |app $(, $argument)*| {
                if let Some($conflict) = app.selected_repo().and_then(|repo| repo.open_conflict()) {
                    $body;
                    app.changed();
                }
            });
        };
    }
    on_conflict!(on_choose, |conflict, block, choice| conflict.choose(block as usize, choice));
    on_conflict!(on_choose_all, |conflict, choice| conflict.choose_all(choice));
    on_conflict!(on_unfold, |conflict, segment| conflict.unfold(segment as usize));
    on_conflict!(on_toggle_base, |conflict, segment| conflict.toggle_base(segment as usize));
    on!(Conflict, on_save, |app| {
        if let Some(repo) = app.selected_repo() {
            spawn(async move { repo.save_conflict().await });
        }
    });

    // A second click may come before the first one is drawn.
    let remove = |paths: &mut Vec<String>, index: i32| {
        if (index as usize) < paths.len() {
            paths.remove(index as usize);
        }
    };
    on!(Preferences, on_remove_folder, |app, index| {
        app.update_settings(|settings| remove(&mut settings.root_folders, index));
    });
    on!(Preferences, on_show_hidden, |app, index| {
        app.update_settings(|settings| remove(&mut settings.hidden_repos, index));
    });
    on!(Preferences, on_set_protected, |app, names| app
        .update_settings(|settings| settings.set_protected_text(&names)));
    on!(Preferences, on_set_merge_source, |app, name| {
        app.update_settings(|settings| settings.merge_source_branch = name.trim().into());
    });
    on!(Preferences, on_set_fetch_before_merge, |app, fetch| {
        app.update_settings(|settings| settings.fetch_before_merge = fetch);
    });
    on!(Preferences, on_set_auto_fetch, |app, minutes| {
        app.update_settings(|settings| settings.auto_fetch_minutes = minutes as u32);
    });
    on!(Preferences, on_set_in_tray, |app, shown| {
        app.update_settings(|settings| settings.show_menu_bar_extra = shown);
    });
    on!(Preferences, on_choose_editor, |app| {
        let app = app.clone();
        spawn(async move {
            if let Some(path) = app.choose_app().await {
                app.update_settings(|settings| settings.editor_app_path = Some(path));
            }
        });
    });
    on!(Preferences, on_choose_terminal, |app| {
        let app = app.clone();
        spawn(async move {
            if let Some(path) = app.choose_app().await {
                app.update_settings(|settings| settings.terminal_app_path = Some(path));
            }
        });
    });
    on!(Preferences, on_reset_editor, |app| app.update_settings(|settings| settings.editor_app_path = None));
    on!(Preferences, on_reset_terminal, |app| app.update_settings(|settings| settings.terminal_app_path = None));

    on!(Toasts, on_hold, |app, id, holding| app.hold_toast(id, holding));
    on!(Toasts, on_close, |app, id| app.close_toast(id));
    on!(Toasts, on_details, |app, id| app.show_toast_details(id));
    on!(Toasts, on_act, |app, id| app.act_on_toast(id));
    on!(Dialog, on_answer, |app, choice| app.answer(choice));
    on!(Dialog, on_copy_details, |app| {
        let details = app.question.borrow().as_ref().map(|open| open.question.details.clone());
        app.copy(&details.unwrap_or_default());
    });
}
