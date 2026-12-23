//! Completion in SQL files, query consoles and the queries of Python strings: `db::complete`
//! with what the connected data source holds. It never waits: without a connection, or while
//! the server is busy, it offers what is known already.

use super::db_ui::SqlCatalog;
use super::Workspace;
use crate::editor::{Editor, SqlAt};
use db::ItemKind;
use gpui::{Context, Entity, Window};
use i18n::tr;
use lsp::CompletionItem;

/// Kinds of the completion list (LSP's numbers): they choose the badge, and a function gets `()`.
fn kind(k: ItemKind) -> u32 {
    match k {
        ItemKind::Column => 5,
        ItemKind::Alias => 6,
        ItemKind::Table | ItemKind::View => 22,
        ItemKind::Schema => 9,
        ItemKind::Function => 3,
        ItemKind::Keyword => 14,
        ItemKind::Join => 1,
    }
}

impl Workspace {
    /// A letter or a dot was typed. True when the caret is in SQL: nothing else completes there.
    pub(super) fn sql_typed(&mut self, ed: &Entity<Editor>, c: char, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !(c == '.' || c == '_' || c.is_alphanumeric()) {
            return false;
        }
        let e = ed.read(cx);
        if !(e.is_sql() || e.is_python()) {
            return false;
        }
        let typed = e.buffer.primary().head - e.word_start_before_caret();
        // The list opens at a word's first letters; closed with Esc, it stays closed.
        if e.completion_open() || (c != '.' && typed > 2) {
            return e.is_sql();
        }
        self.sql_completion(ed, false, window, cx)
    }

    /// Completion at the caret when it is in SQL.
    pub(super) fn sql_completion(&mut self, ed: &Entity<Editor>, explicit: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(at) = ed.update(cx, |e, _| e.sql_at_caret()) else { return false };
        // What only might become a query completes when it is asked to.
        if !explicit && matches!(&at, SqlAt::Python(s, _) if !s.sure) {
            return false;
        }
        let catalog = self.sql_catalog(ed, explicit, window, cx);
        self.nav.completion_gen += 1;
        let my = self.nav.completion_gen;
        let head = ed.read(cx).buffer.primary().head;
        let task = cx.background_executor().spawn(async move {
            let (sql, caret, string) = match &at {
                SqlAt::File(text, caret) => (&text[..], *caret, None),
                SqlAt::Python(s, caret) => (&s.sql[..], *caret, Some(s)),
            };
            let cat = db::Catalog { driver: catalog.driver, schemas: &catalog.schemas, keys: &catalog.keys };
            let found = db::complete(sql, caret, cat, explicit)?;
            let start = head - sql[found.start..caret].chars().count();
            let items: Vec<CompletionItem> = found
                .items
                .into_iter()
                .filter_map(|i| {
                    let insert = match string {
                        Some(s) => s.written(&i.insert)?,
                        None => i.insert,
                    };
                    Some(CompletionItem {
                        label: i.label,
                        insert,
                        detail: i.detail,
                        kind: kind(i.kind),
                        sort: String::new(),
                        range: None,
                        resolve: None,
                        extra: Vec::new(),
                        doc: String::new(),
                    })
                })
                .collect();
            Some((items, start))
        });
        let ed = ed.clone();
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.nav.completion_gen != my {
                    return;
                }
                let shown = found.is_some_and(|(items, start)| ed.update(cx, |e, cx| e.show_sql_completion(items, start, cx)));
                if explicit && !shown {
                    this.status = tr("No suggestions").into();
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }

    /// What the data source of this file holds, as far as it is loaded. Ctrl+Space also
    /// connects it in the background, as opening its console does; typing never does.
    fn sql_catalog(&mut self, ed: &Entity<Editor>, explicit: bool, window: &mut Window, cx: &mut Context<Self>) -> SqlCatalog {
        let Some(path) = ed.read(cx).path.clone() else { return SqlCatalog::default() };
        // A console restored from the last session: its data source is known by its folder.
        let console = path.starts_with(db::config_dir().join("consoles"));
        let model = match self.db_if_open() {
            Some(m) => m,
            None if explicit || console => self.db_model(window, cx),
            None => return SqlCatalog::default(),
        };
        model.update(cx, |m, cx| match m.source_for_file(&path) {
            Some(di) => {
                if explicit && !platform::trust::restricted() {
                    m.connect_quietly(di, cx);
                }
                m.catalog(di, cx)
            }
            None => SqlCatalog::default(),
        })
    }
}
