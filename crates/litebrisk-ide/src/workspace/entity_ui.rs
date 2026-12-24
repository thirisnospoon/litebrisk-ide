//! Generate › Schemas, Routes and Tests…: what a model needs to be served by the project's API
//! (`web::entity`), shown as changes before anything is written. The migration of a Django app
//! is worked out by Django itself.

use super::changes_ui::Change;
use super::Workspace;
use crate::helper_python::{self, Failure, Python};
use gpui::{Context, Window};
use i18n::{tr, trf};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

const SCRIPT: &str = include_str!("../entity_migration.py");
const LIMIT: Duration = Duration::from_secs(60);

#[derive(Deserialize, Default)]
#[serde(default)]
struct Answer {
    files: Vec<(PathBuf, String)>,
    error: Option<String>,
}

/// The new migrations of the app in the folder `app`.
fn django_migrations(root: &Path, app: &str, python: Result<Python, String>) -> Result<Vec<(PathBuf, String)>, String> {
    let mut python = python?;
    let (manage, settings) = run::django::find_manage(root).ok_or_else(|| tr("manage.py was not found").to_string())?;
    let settings = settings.ok_or_else(|| tr("manage.py names no settings module").to_string())?;
    python.cwd = manage.parent().unwrap_or(root).to_path_buf();
    let job = serde_json::json!({"manage": manage, "settings": settings, "app": app});
    let said = helper_python::run(&python, SCRIPT, &job, true, LIMIT, &AtomicBool::new(false)).map_err(|e| match e {
        Failure::Failed(e) => e,
        Failure::TimedOut | Failure::Cancelled => trf("it did not end in {n} seconds", &[("n", &LIMIT.as_secs().to_string())]),
    })?;
    let a: Answer = serde_json::from_slice(&said).map_err(|e| e.to_string())?;
    match a.error {
        Some(e) => Err(e),
        None => Ok(a.files),
    }
}

/// Whether a class looks like a table's model, for the offer in Generate: it is derived from a
/// framework's class, or has columns.
pub(super) fn may_be_model(c: &syntax::ClassInfo) -> bool {
    let column = |f: &syntax::Field| {
        let made_by = f.default.as_deref().and_then(|d| d.split('(').next()).unwrap_or_default();
        f.annotation.as_deref().is_some_and(|a| a.starts_with("Mapped[")) || matches!(made_by.rsplit('.').next(), Some("Column" | "mapped_column"))
    };
    c.bases.iter().any(|(b, _)| matches!(b.as_str(), "Model" | "SQLModel")) || c.class_fields.iter().any(column)
}

impl Workspace {
    /// For the model at the caret.
    pub(super) fn create_entity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.python_editor(window, cx) else {
            return self.show_toast(tr("Put the caret in a model of Django, SQLAlchemy or SQLModel").into(), false, cx);
        };
        let (class, path) = ed.update(cx, |e, _| (e.class_at_caret(), e.path.clone()));
        let (Some(class), Some(path)) = (class, path) else {
            return self.show_toast(tr("Put the caret in a model of Django, SQLAlchemy or SQLModel").into(), false, cx);
        };
        // The project is read from the disk.
        self.save_all(cx);
        let (root, name) = (self.root.clone(), class.name);
        // A restricted project is not asked to be trusted for the migration alone.
        let python = if platform::trust::restricted() { Err(tr("the project is in restricted mode").to_string()) } else { self.helper_python(&root, cx) };
        self.status = trf("Reading the project for {name}…", &[("name", &name)]);
        let class = name.clone();
        let task = cx.background_executor().spawn(async move {
            let index = web::Index::scan(&root);
            let mut plan = index.entity(&path, &class)?;
            let mut files: Vec<Change> = std::mem::take(&mut plan.files).into_iter().map(|f| Change { path: f.path, before: f.before, after: Some(f.after) }).collect();
            if let Some(app) = &plan.django_app {
                match django_migrations(&root, app, python) {
                    Ok(made) if made.is_empty() => plan.notes.push(tr("The model has its migration already").into()),
                    Ok(made) => {
                        // An app without migrations has no package for them yet.
                        if let Some(init) = made.first().and_then(|(p, _)| p.parent()).map(|d| d.join("__init__.py")).filter(|p| !p.exists()) {
                            files.push(Change { path: init, before: None, after: Some(String::new()) });
                        }
                        files.extend(made.into_iter().map(|(path, text)| Change { path, before: None, after: Some(text) }));
                    }
                    Err(e) => plan.notes.push(trf("No migration was made: {error}", &[("error", &e)])),
                }
            }
            Ok::<_, String>((files, plan.notes))
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.status.clear();
                match made {
                    Ok((files, notes)) => {
                        let title = trf("Schemas, Routes and Tests for {name}", &[("name", &name)]);
                        this.preview_changes(title, files, notes, None, window, cx);
                    }
                    Err(e) => this.show_toast(e, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_generate_offers_it() {
        let of = |src: &str| syntax::class_at(&syntax::parse_full(syntax::Lang::Python, src, None).unwrap(), src, src.len() - 2).is_some_and(|c| may_be_model(&c));
        for src in ["class A(models.Model):\n    pass\n", "class A(SQLModel, table=True):\n    x: int\n", "class A(Base):\n    id: Mapped[int]\n", "class A(Base):\n    id = sa.Column(sa.Integer)\n"] {
            assert!(of(src), "{src}");
        }
        assert!(!of("class A(BaseModel):\n    column: int = 1\n") && !of("class A:\n    x = Columns()\n"));
    }
}
