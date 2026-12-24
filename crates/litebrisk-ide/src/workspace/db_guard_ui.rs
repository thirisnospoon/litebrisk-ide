//! Data sources marked as production: the red frame around their consoles and tables, and the
//! question before a statement that changes data, with the number of rows it would change.

use super::db_form_ui::Form;
use super::db_ui::{Conn, DbModel};
use super::{Tab, Workspace};
use crate::editor::masked_message;
use crate::theme::{ui_font, ui_px, Theme};
use crate::ui_kit::OneLine as _;
use db::{Canceller, Driver};
use gpui::prelude::*;
use gpui::{div, px, AnyElement, App, Context, Entity, Window};
use i18n::{tr, trf};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// So long the rows are counted, on the connection the statement will run on.
const COUNTING: Duration = Duration::from_secs(5);
/// Statements that are listed with their numbers.
const LISTED: usize = 12;
const SHOWN: usize = 4000;

/// The counting of a question on the screen. It must not go on once the statement itself runs,
/// and stopping it must not reach that statement.
struct Counting {
    /// Whether it has ended. Held while the cancel is sent, and taken by the counting before it
    /// gives the connection back.
    ended: Arc<Mutex<bool>>,
    cancel: Canceller,
}

impl Counting {
    fn stop(&self) {
        let (ended, cancel) = (self.ended.clone(), self.cancel.clone());
        std::thread::spawn(move || {
            let ended = ended.lock().unwrap_or_else(PoisonError::into_inner);
            if !*ended {
                cancel.cancel();
            }
        });
    }
}

impl Drop for Counting {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What a data source shows of itself where its data is.
struct Marked {
    title: String,
    production: bool,
}

/// The number of rows for each statement, where it can be known.
fn count(conn: &Conn, ended: &Mutex<bool>, statements: &[String], driver: Driver) -> Vec<Option<u64>> {
    // Something else runs on it: the answer would come too late.
    let Ok(mut c) = conn.try_lock() else { return vec![None; statements.len()] };
    let numbers = statements.iter().map(|s| db::count_affected(c.as_mut(), s, driver)).collect();
    *ended.lock().unwrap_or_else(PoisonError::into_inner) = true;
    numbers
}

fn rows_text(driver: Driver, n: u64) -> String {
    let n = n.to_string();
    let n = [("n", n.as_str())];
    match driver {
        Driver::Redis => trf("{n} key(s)", &n),
        Driver::MongoDb => trf("{n} document(s)", &n),
        _ => trf("{n} row(s)", &n),
    }
}

fn note(statements: &[String], numbers: Option<&[Option<u64>]>, driver: Driver) -> String {
    let of = |i: usize| match numbers.map(|n| n.get(i).copied().flatten()) {
        None => tr("counting…").to_string(),
        Some(None) => tr("the number of rows is not known").to_string(),
        Some(Some(n)) => rows_text(driver, n),
    };
    if statements.len() == 1 {
        return trf("What it changes: {rows}", &[("rows", &of(0))]);
    }
    let mut lines: Vec<String> = statements.iter().take(LISTED).enumerate().map(|(i, s)| format!("{}. {}: {}", i + 1, short(s), of(i))).collect();
    if statements.len() > LISTED {
        lines.push(trf("and {n} more", &[("n", &(statements.len() - LISTED).to_string())]));
    }
    lines.join("\n")
}

fn short(statement: &str) -> String {
    let line = masked_message(statement).split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(70) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line,
    }
}

impl Workspace {
    /// Asks before `text` runs on the production data source `id`.
    pub(super) fn confirm_production(&mut self, id: String, text: String, origin: Option<(PathBuf, usize, usize)>, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.db_model(window, cx);
        let Some((di, driver)) = m.read(cx).index_of(&id).and_then(|di| Some((di, m.read(cx).driver(di)?))) else { return };
        let statements: Vec<String> = db::changing(&text, driver).into_iter().map(str::to_string).collect();
        self.ask_production(&m, di, statements, true, window, cx, move |this, window, cx| {
            this.db_model(window, cx).update(cx, |m, cx| {
                if let Some(di) = m.index_of(&id) {
                    m.run_confirmed(di, text.clone(), origin.clone(), cx);
                }
            });
        });
    }

    /// The same for the changes made in a table's grid: a statement a row, by its key.
    pub(super) fn confirm_grid_changes(&mut self, grid: Entity<crate::grid_view::GridView>, changes: Vec<db::Statement>, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.db_model(window, cx);
        let Some(di) = grid.read(cx).source.as_ref().and_then(|s| m.read(cx).index_of(&s.0)) else { return };
        let shown = changes.iter().map(|s| s.shown.clone()).collect();
        self.ask_production(&m, di, shown, false, window, cx, move |this, window, cx| {
            this.db_model(window, cx).update(cx, |m, cx| m.submit_confirmed(grid.clone(), changes.clone(), cx));
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn ask_production(
        &mut self,
        m: &Entity<DbModel>,
        di: usize,
        statements: Vec<String>,
        counted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        go: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) {
        let Some((name, place, driver)) = m.read(cx).sources().get(di).map(|ds| (ds.display_name(), ds.place(), ds.driver)) else { return };
        let connection = m.read(cx).connection(di).filter(|_| counted);
        // Ends with the question.
        let counting: Rc<RefCell<Option<Counting>>> = Rc::default();
        let held = counting.clone();
        let run = move |this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            held.borrow_mut().take();
            this.close_form(window, cx);
            go(this, window, cx);
        };
        let mut f = Form::new(trf("Change data in production: {source}", &[("source", &name)]), tr("Run in Production"), Vec::new(), run, cx);
        f.code = masked_message(&statements.iter().map(|s| format!("{};", s.trim().trim_end_matches(';'))).collect::<Vec<_>>().join("\n")).chars().take(SHOWN).collect();
        f.warning = Some(trf("This changes the production database {place}.", &[("place", &place)]));
        f.careful = true;
        f.note = match (&connection, counted) {
            (Some(_), _) => note(&statements, None, driver),
            (None, true) => note(&statements, Some(&[]), driver),
            (None, false) => trf("Rows changed: {n}", &[("n", &statements.len().to_string())]),
        };
        self.open_form(f, window, cx);
        let Some((conn, cancel)) = connection else { return };
        let ended = Arc::new(Mutex::new(false));
        *counting.borrow_mut() = Some(Counting { ended: ended.clone(), cancel });
        // The closure in the form holds the other one: when it is gone, so is the question.
        let question = Rc::downgrade(&counting);
        drop(counting);
        let task = cx.background_executor().spawn({
            let statements = statements.clone();
            async move { count(&conn, &ended, &statements, driver) }
        });
        let limit = question.clone();
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(COUNTING).await;
            if let Some(c) = limit.upgrade() {
                if let Some(c) = &*c.borrow() {
                    c.stop();
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let numbers = task.await;
            let _ = this.update(cx, |this, cx| {
                if question.upgrade().is_none() {
                    return;
                }
                if let Some(f) = &mut this.form {
                    f.note = note(&statements, Some(&numbers), driver);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A dialog that writes into a data source says so when that is a production database.
    pub(super) fn warn_of_production(&mut self, di: usize, cx: &mut Context<Self>) {
        let Some(m) = self.db_if_open() else { return };
        let r = m.read(cx);
        let Some(ds) = r.sources().get(di).filter(|ds| ds.is_production()) else { return };
        let warning = trf("This changes the production database {place}.", &[("place", &ds.place())]);
        if let Some(f) = &mut self.form {
            f.careful = true;
            f.warning = Some(f.warning.take().map_or(warning.clone(), |w| format!("{warning} {w}")));
        }
    }

    fn marked(&self, di: usize, cx: &App) -> Option<Marked> {
        let ds = self.db.model_ref(cx)?.sources().get(di)?;
        (ds.production == Some(true) || ds.read_only).then(|| {
            let kind = match (ds.is_production(), ds.read_only) {
                (true, true) => tr("Production, read-only"),
                (true, false) => tr("Production"),
                _ => tr("Read-only"),
            };
            Marked { title: format!("{kind} · {} · {}", ds.display_name(), ds.place()), production: ds.is_production() }
        })
    }

    /// The frame of a tab that shows data of a production database, or sends statements to it.
    pub(super) fn with_production_frame(&self, tab: &Tab, body: AnyElement, cx: &App) -> AnyElement {
        let di = self.db.model_ref(cx).and_then(|m| match tab {
            Tab::Grid(g) => m.index_of(&g.read(cx).source.as_ref()?.0),
            Tab::Editor(e) => {
                let e = e.read(cx);
                m.source_for_file(e.path.as_deref().filter(|_| e.is_sql())?)
            }
            _ => None,
        });
        self.production_frame(di, body, cx)
    }

    pub(super) fn production_frame(&self, di: Option<usize>, body: AnyElement, cx: &App) -> AnyElement {
        let Some(Marked { title, production }) = di.and_then(|di| self.marked(di, cx)) else { return body };
        let color = if production { Theme::error() } else { Theme::text_muted() };
        div()
            .size_full()
            .flex()
            .flex_col()
            .when(production, |d| d.border_2().border_color(color))
            .child(
                div()
                    .flex_none()
                    .h(ui_px(20.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .bg(color.opacity(0.12))
                    .text_color(color)
                    .font_family(ui_font())
                    .text_size(ui_px(11.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(div().flex_1().min_w_0().one_line().child(title)),
            )
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}

impl DbModel {
    /// "This looks like a production database", above the tree: once for a data source.
    pub(super) fn render_production_guess(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ds = self.guessed()?;
        let id = ds.id.clone();
        let answer = |key: &'static str, label: &'static str, yes: bool, cx: &mut Context<Self>| {
            let id = id.clone();
            div()
                .id(key)
                .text_color(Theme::accent())
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_production(&id, yes, cx)))
        };
        Some(
            div()
                .flex_none()
                .mx(px(8.))
                .mb(px(6.))
                .p(px(8.))
                .rounded(px(crate::ui_kit::RADIUS))
                .bg(Theme::error().opacity(0.1))
                .text_size(ui_px(12.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(trf("{name} looks like a production database. Marked as one, it has a red frame and asks before every change.", &[("name", &ds.display_name())]))
                .child(div().flex().flex_wrap().gap(px(12.)).child(answer("db-production", tr("Mark as Production"), true, cx)).child(answer("db-not-production", tr("It Is Not"), false, cx)))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_changes() {
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(note(&s(&["delete from t"]), None, Driver::Postgres), "What it changes: counting…");
        assert_eq!(note(&s(&["delete from t"]), Some(&[Some(7)]), Driver::Postgres), "What it changes: 7 row(s)");
        assert_eq!(note(&s(&["DEL a", "SET b 1"]), Some(&[Some(1), None]), Driver::Redis), "1. DEL a: 1 key(s)\n2. SET b 1: the number of rows is not known");
        let many = vec!["drop table t".to_string(); LISTED + 3];
        assert!(note(&many, Some(&[]), Driver::Sqlite).ends_with("and 3 more"));
        assert_eq!(short(&"ж ".repeat(90)).chars().count(), 71);
    }
}
