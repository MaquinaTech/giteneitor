//! Reviewing a whole branch: its files, what the user has already seen of them and the comments for the agent.

use std::rc::Rc;

use giteneitor_core::{FileChange, GitError, HunkAction, Repository, Review, ReviewFile, Reviewed};

use crate::agents::{Agent, Comment, State, connect::Connection, message, now};
use crate::app::{App, Question};
use crate::document::{Document, Kind, visible};
use crate::repo::{DiffState, RepoModel};
use crate::tasks::{blocking, spawn};
use crate::ui::{Activity, ToastStyle};

/// The lines of the open file that a comment is about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub is_old: bool,
    pub start: u32,
    pub end: u32,
    pub code: String,
}

impl Document {
    /// What a comment on some lines of the screen is about: the new version of the file, or the old one if they were all
    /// removed. `None` if they are not code.
    pub fn place(&self, from: usize, to: usize) -> Option<Place> {
        let lines = self.lines.get(from..=to.min(self.lines.len().checked_sub(1)?))?;
        let is_old = !lines.iter().any(|line| line.new_number.is_some());
        let numbered = |line: &&crate::document::Line| if is_old { line.old_number } else { line.new_number };
        let numbers = || lines.iter().filter_map(|line| numbered(&line));
        let code: Vec<&str> =
            lines.iter().filter(|line| numbered(line).is_some()).map(|line| line.text.trim_end()).collect();
        Some(Place { is_old, start: numbers().min()?, end: numbers().max()?, code: code.join("\n") })
    }

    /// The lines of the screen that a comment is about.
    pub fn lines_of(&self, comment: &Comment) -> impl Iterator<Item = usize> {
        let range = comment.start..=comment.end;
        let is_old = comment.is_old;
        let is_there = move |line: &crate::document::Line| {
            let number = if is_old { line.old_number } else { line.new_number };
            // The old side of a line that did not change is the new one of the comments on it.
            number.is_some_and(|number| range.contains(&number)) && (!is_old || line.kind == Kind::Removed)
        };
        self.lines.iter().enumerate().filter(move |(_, line)| is_there(line)).map(|(index, _)| index)
    }
}

impl RepoModel {
    // MARK: The branch

    /// Shows the whole branch, or only what is not committed.
    pub fn set_reviewing(self: &Rc<Self>, reviewing: bool) {
        if self.reviewing.replace(reviewing) == reviewing {
            return;
        }
        self.composing.take();
        *self.diff.borrow_mut() = DiffState::Nothing;
        if reviewing {
            self.load_review(true);
        }
        self.load_diff();
        self.changed();
    }

    /// The branch is on the screen, or it is needed to compare it with that of another worktree.
    fn needs_review(self: &Rc<Self>) -> bool {
        self.reviewing.get() || self.app().is_some_and(|app| !app.relatives(self).is_empty())
    }

    /// After the status was read. `is_new`: there is something different in it.
    pub fn update_review(self: &Rc<Self>, is_new: bool, reload_diff: bool) {
        let is_missing = self.review.borrow().is_none();
        if self.needs_review() && (self.reviewing.get() || is_new || is_missing) {
            self.load_review(reload_diff);
        }
    }

    /// What the branch may have started from: the first group that exists counts, and in it the nearest to the current
    /// commit. The branch in the preferences may not be in every repository.
    fn bases(&self) -> Vec<Vec<String>> {
        let current = self.head().branch.unwrap_or_default();
        let mut groups: Vec<Vec<String>> = Vec::new();
        let default = self.default_branch.borrow().clone();
        for branch in self.base_branch().map(|(branch, _)| branch).into_iter().chain(default) {
            let mut names = vec![self.on_remote(&branch), branch];
            names.dedup();
            names.retain(|name| *name != current);
            if !names.is_empty() && !groups.contains(&names) {
                groups.push(names);
            }
        }
        if !["main", "master"].contains(&current.as_str()) {
            groups.push(vec!["main".to_owned(), "master".to_owned()]);
        }
        groups
    }

    pub fn can_review(&self) -> bool {
        let head = self.head();
        // The branch that the others start from, as it is on the remote.
        let is_base = self.base_branch().is_some_and(|(base, _)| Some(&base) == head.branch.as_ref());
        let is_plain = is_base && head.ahead == 0 && self.status().is_clean();
        // Until the remote is read there is a base: a button that appears later moves the others under the mouse.
        let has_base = !self.remote_known.get() || !self.bases().is_empty();
        let is_possible = head.commit.is_some() && !self.needs_permission() && has_base;
        is_possible && (self.reviewing.get() || !is_plain)
    }

    fn load_review(self: &Rc<Self>, reload_diff: bool) {
        self.review_reload.set(self.review_reload.get() || reload_diff);
        let this = self.clone();
        spawn(async move {
            // Those that are only to compare go one by one.
            let mut turn = None;
            if let Some(app) = this.app().filter(|_| !this.reviewing.get()) {
                if this.review_waits.replace(true) {
                    return;
                }
                turn = Some(app.background.enter().await);
                this.review_waits.set(false);
            }
            // The one that is running ends and is shown, also if files change all the time. Another one follows it.
            this.review_again.set(true);
            if this.review_loads.replace(true) {
                return;
            }
            while this.review_again.replace(false) {
                this.load_remote(false).await;
                let bases = this.bases();
                let found = this.read(move |repository| nearest(repository, bases)).await;
                this.show_review(found);
            }
            this.review_loads.set(false);
            drop(turn);
        });
    }

    fn show_review(self: &Rc<Self>, found: Result<Option<(String, Review)>, GitError>) {
        let reload = self.review_reload.replace(false);
        let before = self.reviewed_file();
        let error = found.as_ref().err().map(ToString::to_string);
        let (base, review) = found.ok().flatten().unzip();
        *self.review_error.borrow_mut() = error;
        *self.review_base.borrow_mut() = base.unwrap_or_default();
        *self.review.borrow_mut() = Some(Rc::new(review.unwrap_or_default()));
        let after = self.reviewed_file();
        if self.reviewing.get() && (reload || before != after) {
            self.load_diff();
        }
        self.changed();
    }

    fn review_files(&self) -> Vec<ReviewFile> {
        self.review.borrow().as_ref().map(|review| review.files.clone()).unwrap_or_default()
    }

    /// The file of the branch that is on the right.
    pub fn reviewed_file(&self) -> Option<ReviewFile> {
        let path = self.review_selected.borrow().clone()?;
        self.review.borrow().as_ref()?.files.iter().find(|file| file.change.path == path).cloned()
    }

    /// The file on the right, whatever the list is, and whether it is its staged version.
    pub fn shown_change(&self) -> Option<(FileChange, bool)> {
        if self.reviewing.get() {
            self.reviewed_file().map(|file| (file.change, false))
        } else {
            self.selected_change()
        }
    }

    pub fn select_review(self: &Rc<Self>, path: Option<String>) {
        if self.review_selected.replace(path.clone()) != path {
            self.review_whole.set(false);
            self.composing.take();
            self.load_diff();
            self.changed();
        }
    }

    /// Selects the file `step` rows away, and returns its row.
    pub fn move_review(self: &Rc<Self>, step: i32) -> i32 {
        let files = self.review_files();
        let selected = self.review_selected.borrow().clone();
        let current = files.iter().position(|file| Some(&file.change.path) == selected.as_ref());
        let last = files.len().min(crate::view::MAX_ROWS).saturating_sub(1);
        let next = current.map_or(0, |index| index.saturating_add_signed(step as isize).min(last));
        let Some(file) = files.get(next) else { return -1 };
        self.select_review(Some(file.change.path.clone()));
        next as i32
    }

    /// The open file changed since it was reviewed, and only that is on the screen.
    pub fn shows_since_review(&self) -> bool {
        !self.review_whole.get() && self.reviewed_file().is_some_and(|file| file.reviewed == Reviewed::Changed)
    }

    pub fn show_since_review(self: &Rc<Self>, since: bool) {
        if self.review_whole.replace(!since) == since {
            self.load_diff();
            self.changed();
        }
    }

    /// Marks files as reviewed, or not. The open one goes on to the next that is not.
    pub async fn mark_reviewed(self: Rc<Self>, paths: Vec<String>, reviewed: bool) {
        // One after the other: each one writes all the marks.
        let turn = self.marks.enter().await;
        let open = self.review_selected.borrow().clone().filter(|open| paths == [open.clone()]);
        let loaded = self.loaded_diff().filter(|loaded| loaded.is_review && Some(&loaded.item.path) == open.as_ref());
        // The user has not seen it yet.
        let is_loading = loaded.is_none() && matches!(&*self.diff.borrow(), DiffState::Loading | DiffState::Loaded(_));
        if reviewed && open.is_some() && is_loading {
            return;
        }
        let seen = loaded.map(|loaded| (loaded.item.path.clone(), loaded.seen.clone()));
        let marked = self.read(move |repository| {
            let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
            if reviewed {
                repository.mark_reviewed(&paths, seen.as_ref().map(|(path, version)| (path.as_str(), version)))
            } else {
                repository.unmark_reviewed(&paths).map(|_| true)
            }
        });
        let marked = marked.await;
        drop(turn);
        match marked {
            Ok(true) => {
                let files = self.review_files();
                if let (true, Some(open)) = (reviewed, open) {
                    let at = files.iter().position(|file| file.change.path == open).unwrap_or(0);
                    let others = files.iter().skip(at + 1).chain(files.iter().take(at));
                    let next = others.into_iter().find(|file| file.reviewed != Reviewed::Yes);
                    if let Some(next) = next {
                        self.select_review(Some(next.change.path.clone()));
                    }
                }
                self.load_review(false);
            }
            Ok(false) => {
                if let Some(app) = self.app() {
                    let message = app.text(|strings| strings.invoke_changed_while_reviewing());
                    app.toast(ToastStyle::Warning, message, None, None);
                }
                self.load_review(true);
            }
            Err(error) => self.report(&error),
        }
    }

    /// The opposite of what the open file has.
    pub fn toggle_reviewed(self: &Rc<Self>, path: Option<String>) {
        let Some(path) = path.or_else(|| self.review_selected.borrow().clone()) else { return };
        let Some(file) = self.review_files().into_iter().find(|file| file.change.path == path) else { return };
        let this = self.clone();
        spawn(async move { this.mark_reviewed(vec![path], file.reviewed != Reviewed::Yes).await });
    }

    pub fn mark_all_reviewed(self: &Rc<Self>) {
        let pending = |file: ReviewFile| (file.reviewed != Reviewed::Yes).then_some(file.change.path);
        let paths: Vec<String> = self.review_files().into_iter().filter_map(pending).collect();
        if !paths.is_empty() {
            let this = self.clone();
            spawn(async move { this.mark_reviewed(paths, true).await });
        }
    }

    // MARK: Blocks

    /// Stages, unstages or discards a block of the open diff.
    pub async fn act_on_hunk(self: Rc<Self>, number: usize, action: HunkAction) {
        let (Some(app), Some(loaded), Some((change, _))) = (self.app(), self.loaded_diff(), self.selected_change())
        else {
            return;
        };
        let Some(hunk) = loaded.document.hunk(number).filter(|_| !self.is_busy()) else { return };
        if action == HunkAction::Discard {
            let big = self.too_big_to_save(std::slice::from_ref(&change)).await;
            let question = Question {
                title: app.text(|strings| strings.invoke_discard_hunk()),
                message: app.text(|strings| strings.invoke_discard_message(false)),
                details: app.not_saved(&big),
                confirm: app.text(|strings| strings.invoke_discard()),
                destructive: true,
                ..Default::default()
            };
            if !app.confirm(question).await {
                return;
            }
        }
        let activity = match action {
            HunkAction::Stage => Activity::Staging,
            HunkAction::Unstage => Activity::Unstaging,
            HunkAction::Discard => Activity::Discarding,
        };
        let done = self.perform(activity, move |repository| repository.apply_hunk(&change, action, number, &hunk));
        match done.await {
            Some(Some(point)) => {
                let undo = self.undo_with(&app, point);
                app.toast(ToastStyle::Success, app.text(|strings| strings.invoke_discarded()), None, Some(undo));
            }
            // The file may be different from what is on the screen.
            None => self.refresh(true),
            _ => {}
        }
    }

    // MARK: Comments

    /// Reads the comments of this worktree and what the agents did with them.
    pub async fn load_comments(self: &Rc<Self>) {
        let Some(app) = self.app() else { return };
        let (store, path) = (app.agents.clone(), self.path.clone());
        let (comments, answers) = blocking(move || (store.comments(&path), store.answers(&path))).await;
        // Those being written now are the good ones.
        if self.comments.borrow().is_empty() {
            *self.comments.borrow_mut() = comments;
        }
        *self.answers.borrow_mut() = answers;
        self.changed();
    }

    /// `false` if they could not be written.
    fn save_comments(&self) -> bool {
        let Some(app) = self.app() else { return false };
        let (store, path, comments) = (app.agents.clone(), self.path.clone(), self.comments.borrow().clone());
        // On this thread, so that they are written in order. They are a few lines.
        let result = store.save_comments(&path, comments);
        if let Err(error) = &result {
            app.toast(ToastStyle::Error, error.to_string(), None, None);
        }
        self.changed();
        result.is_ok()
    }

    /// Opens the box to comment on the selected lines.
    pub fn start_comment(&self) {
        let (Some(loaded), Some((change, _))) = (self.loaded_diff(), self.shown_change()) else { return };
        let document = &loaded.document;
        let (from, to) = loaded.selection.get().range();
        // A selection that ends at the start of a line does not have that line.
        let last = if to.byte == 0 && to.line > from.line { to.line - 1 } else { to.line };
        // Nothing was chosen, or only the title of a block: the first change after it.
        let is_change = |line: &crate::document::Line| matches!(line.kind, Kind::Added | Kind::Removed);
        let place = document.place(from.line, last).or_else(|| {
            let first = from.line + document.lines.get(from.line..)?.iter().position(is_change)?;
            document.place(first, first)
        });
        let Some(Place { is_old, start, end, code }) = place else { return };
        let (id, text) = (String::new(), String::new());
        let comment = Comment { id, path: change.path, is_old, start, end, code, text, sent: false };
        *self.composing.borrow_mut() = Some(comment);
        self.changed();
    }

    pub fn edit_comment(&self, id: &str) -> Option<String> {
        let comment = self.comments.borrow().iter().find(|comment| comment.id == id).cloned()?;
        let text = comment.text.clone();
        *self.composing.borrow_mut() = Some(comment);
        self.changed();
        Some(text)
    }

    pub fn cancel_comment(&self) {
        self.composing.take();
        self.changed();
    }

    pub fn save_comment(&self, text: &str) {
        let Some(mut comment) = self.composing.borrow_mut().take_if(|_| !text.trim().is_empty()) else { return };
        let mut comments = self.comments.borrow_mut();
        comments.retain(|other| other.id != comment.id);
        // One that the agent already has and changes is another one.
        if comment.id.is_empty() || comment.sent {
            comment.id = format!("{:x}{:x}", now(), comments.len());
        }
        (comment.text, comment.sent) = (text.trim().to_owned(), false);
        comments.push(comment);
        comments.sort_by(|one, other| (&one.path, one.start, &one.id).cmp(&(&other.path, other.start, &other.id)));
        drop(comments);
        self.save_comments();
    }

    pub fn delete_comment(&self, id: &str) {
        self.comments.borrow_mut().retain(|comment| comment.id != id);
        self.save_comments();
    }

    pub async fn clear_comments(self: Rc<Self>) {
        let Some(app) = self.app() else { return };
        let is_open = |comment: &Comment| !self.answers.borrow().get(&comment.id).is_some_and(|answer| answer.resolved);
        let open = self.comments.borrow().iter().filter(|comment| is_open(comment)).count();
        let question = Question {
            title: app.text(|strings| strings.invoke_clear_comments_question(open as i32)),
            confirm: app.text(|strings| strings.invoke_clear_comments()),
            destructive: true,
            ..Default::default()
        };
        if open == 0 || app.confirm(question).await {
            self.comments.borrow_mut().clear();
            self.save_comments();
        }
    }

    /// The comments that are not resolved, to paste them to any agent.
    pub fn copy_comments(&self) {
        let Some(app) = self.app() else { return };
        let answers = self.answers.borrow();
        let is_open = |comment: &&Comment| !answers.get(&comment.id).is_some_and(|answer| answer.resolved);
        let open: Vec<Comment> = self.comments.borrow().iter().filter(is_open).cloned().collect();
        if !open.is_empty() {
            app.copy(&message(&self.path, &open));
            app.toast(ToastStyle::Success, app.text(|strings| strings.invoke_comments_copied()), None, None);
        }
    }

    /// Leaves the comments where the hooks of the agents find them.
    pub async fn send_comments(self: Rc<Self>) {
        let Some(app) = self.app() else { return };
        app.load_connections().await;
        let is_connected = |agent: &Agent| {
            app.connections.borrow().get(agent).is_some_and(|connection| *connection == Connection::Connected)
        };
        if !Agent::ALL.iter().any(is_connected) {
            let question = Question {
                title: app.text(|strings| strings.invoke_no_agent_connected()),
                message: app.text(|strings| strings.invoke_no_agent_connected_message()),
                confirm: app.text(|strings| strings.invoke_open_settings()),
                ..Default::default()
            };
            if app.confirm(question).await
                && let Some(window) = app.window.upgrade()
            {
                window.set_settings_open(true);
            }
            return;
        }
        let before = self.comments.borrow().clone();
        self.comments.borrow_mut().iter_mut().for_each(|comment| comment.sent = true);
        if !self.save_comments() {
            *self.comments.borrow_mut() = before;
            self.changed();
            return;
        }
        let sessions = app.sessions_in(&self);
        let is_there = |state: State| sessions.iter().any(|session| session.state == state);
        let wakes = sessions.iter().any(|session| session.state == State::Finished && session.waits);
        let message = app.text(|strings| {
            if is_there(State::Working) || is_there(State::Waiting) {
                strings.invoke_comments_when_finished()
            } else if wakes {
                strings.invoke_comments_sent()
            } else {
                strings.invoke_comments_with_next_message()
            }
        });
        app.toast(ToastStyle::Success, message, None, None);
    }

    /// Opens the file of a comment, at its line.
    pub fn show_comment(self: &Rc<Self>, id: &str) {
        let Some(comment) = self.comments.borrow().iter().find(|comment| comment.id == id).cloned() else { return };
        let is_open = self.shown_change().is_some_and(|(change, _)| change.path == comment.path);
        if !is_open {
            let status = self.status();
            let change = status.changes.iter().find(|change| change.path == comment.path);
            if let Some(change) = change.filter(|_| !self.reviewing.get()) {
                let item = crate::repo::Item { path: comment.path.clone(), staged: change.unstaged.is_none() };
                self.select(item, false, false);
            } else {
                self.set_reviewing(true);
                self.select_review(Some(comment.path.clone()));
            }
        }
        *self.wanted_line.borrow_mut() = Some(comment);
        self.changed();
    }
}

/// The review against the first group of branches with one that exists.
fn nearest(repository: &Repository, bases: Vec<Vec<String>>) -> Result<Option<(String, Review)>, GitError> {
    for group in bases {
        let mut best: Option<(String, Review)> = None;
        for base in group {
            if let Some(review) = repository.review(&base)?
                && best.as_ref().is_none_or(|(_, other)| review.commits < other.commits)
            {
                best = Some((base, review));
            }
        }
        if best.is_some() {
            return Ok(best);
        }
    }
    Ok(None)
}

impl App {
    /// The name of the place of a comment: `src/a.rs:12-14`.
    pub fn place_text(comment: &Comment) -> String {
        let lines = if comment.start == comment.end {
            comment.start.to_string()
        } else {
            format!("{}–{}", comment.start, comment.end)
        };
        format!("{}:{lines}", visible(&comment.path))
    }
}
