//! Restore points: files as they were before something deleted or changed them.

use std::path::PathBuf;
use std::rc::Rc;

use giteneitor_core::{FileChange, Repository, RestorePoint, RestoreReason};
use slint::SharedString;

use crate::app::{App, ToastAction};
use crate::repo::RepoModel;
use crate::tasks::spawn;
use crate::ui::{Activity, ToastStyle};

/// The list, when it is open.
pub struct Points {
    pub repo: PathBuf,
    pub points: Vec<RestorePoint>,
    pub is_loading: bool,
}

impl App {
    /// The part of a question that says what would be lost for good.
    pub fn not_saved(&self, files: &[String]) -> SharedString {
        if files.is_empty() {
            return SharedString::new();
        }
        let title = self.text(|strings| strings.invoke_too_big_to_save());
        format!("{title}\n\n{}", files.join("\n")).into()
    }

    pub fn open_restore_points(self: &Rc<Self>, repo: Rc<RepoModel>) {
        *self.points.borrow_mut() = Some(Points { repo: repo.path.clone(), points: Vec::new(), is_loading: true });
        self.changed();
        let app = self.clone();
        spawn(async move { app.load_restore_points(&repo).await });
    }

    async fn load_restore_points(&self, repo: &Rc<RepoModel>) {
        let points = repo.read(Repository::restore_points).await;
        if let Some(open) = self.points.borrow_mut().as_mut().filter(|open| open.repo == repo.path) {
            open.points = points.unwrap_or_default();
            open.is_loading = false;
        }
        self.changed();
    }

    pub fn close_restore_points(&self) {
        if self.points.take().is_some() {
            self.changed();
        }
    }

    pub fn restore_from_list(self: &Rc<Self>, index: usize) {
        let point = self.points.borrow().as_ref().and_then(|open| open.points.get(index).cloned());
        if let (Some(repo), Some(point)) = (self.selected_repo(), point) {
            self.close_restore_points();
            spawn(async move { repo.restore(point).await });
        }
    }

    pub fn save_restore_point(self: &Rc<Self>) {
        let Some(repo) = self.selected_repo() else { return };
        let app = self.clone();
        spawn(async move {
            let save = |repository: &Repository| repository.save_everything(RestoreReason::Manual);
            if let Some(None) = repo.perform(Activity::Saving, save).await {
                app.toast(ToastStyle::Info, app.text(|strings| strings.invoke_nothing_to_save()), None, None);
            }
            app.load_restore_points(&repo).await;
        });
    }
}

impl RepoModel {
    pub async fn restore(self: Rc<Self>, point: RestorePoint) {
        let Some(restored) = self.perform(Activity::Restoring, move |repository| repository.restore(&point)).await
        else {
            return;
        };
        let Some(app) = self.app() else { return };
        let undo = restored.before.map(|point| self.undo_with(&app, point));
        let message = app.text(|strings| strings.invoke_restored(restored.files as i32));
        if restored.skipped.is_empty() {
            app.toast(ToastStyle::Success, message, None, undo);
        } else {
            let skipped = app.text(|strings| strings.invoke_not_restored(restored.skipped.len() as i32));
            app.toast(ToastStyle::Warning, format!("{message}. {skipped}"), Some(restored.skipped.join("\n")), undo);
        }
    }

    /// The button of a message that puts things back.
    pub fn undo_with(&self, app: &App, point: RestorePoint) -> (SharedString, ToastAction) {
        (app.text(|strings| strings.invoke_undo()), ToastAction::Restore(self.path.clone(), Box::new(point)))
    }

    /// The files among `changes` that a restore point cannot have.
    pub async fn too_big_to_save(self: &Rc<Self>, changes: &[FileChange]) -> Vec<String> {
        let changes = changes.to_vec();
        self.read(move |repository| Ok(repository.too_big_to_save(&changes))).await.unwrap_or_default()
    }
}
