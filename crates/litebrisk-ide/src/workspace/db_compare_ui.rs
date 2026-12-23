//! Compare Databases: the tables of two schemas, or the rows of one table by its key. The
//! differences are listed in Services; the statements that would make the second like the first
//! are written into its console, and never run by themselves.

use super::db_form_ui::{Form, Item, Work};
use super::db_plan_ui::Shown;
use super::db_ui::{After, Conn, DbModel};
use super::report_list::{Line, ReportEvent, ReportList};
use super::Workspace;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use db::sync::{self, Difference, RowDifference, Shape, Side, What};
use db::{Schema, TableKind};
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, FocusHandle, Subscription, Window};
use i18n::{tr, trf};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Differences of rows the list shows; the script has all of them.
const MAX_LINES: usize = 5000;

pub(super) struct Comparison {
    pub title: String,
    pub list: Entity<ReportList>,
    pub focus: FocusHandle,
    /// The data source the script is for.
    target: String,
    side: Side,
    found: Found,
    folded: HashSet<String>,
    /// What each line is about.
    lines: Vec<On>,
}

enum Found {
    /// The differences, and which of them go into the script.
    Structure(Vec<Difference>, Vec<bool>),
    Rows(String, sync::Rows),
}

#[derive(Clone)]
enum On {
    Table(String),
    Difference(usize),
    Nothing,
}

struct Setup {
    /// The data sources offered, by id.
    ids: Vec<String>,
    /// What each side shows now, to fill the choices once a side is connected.
    schemas: [Vec<Schema>; 2],
    _model: Subscription,
}

type Shared = Rc<RefCell<Setup>>;

/// What to make the other like, and what to change.
const SIDES: usize = 2;

fn text(v: &Option<String>) -> String {
    let t = v.as_deref().unwrap_or("null").replace(['\r', '\n'], " ");
    if t.chars().count() > 60 { t.chars().take(60).chain(['…']).collect() } else { t }
}

fn key_text(key: &[Option<String>]) -> String {
    key.iter().map(text).collect::<Vec<_>>().join(", ")
}

fn structure_line(d: &Difference, on: bool) -> Line {
    let what = match d.what {
        What::Table => tr("table"),
        What::View => tr("view"),
        What::Column => tr("column"),
        What::Type => tr("type of"),
        What::Nullable => tr("empty values in"),
        What::Key => tr("key"),
        What::Index => tr("index"),
    };
    let note = match (d.source.is_empty(), d.target.is_empty()) {
        (_, true) => trf("to add: {what}", &[("what", &d.source)]),
        (true, _) => trf("only here: {what}", &[("what", &d.target)]),
        _ => format!("{} → {}", d.target, d.source),
    };
    Line { depth: 1, checked: Some(on), text: format!("{what} {}", d.name).into(), note: note.into(), warn: d.destroys(), ..Default::default() }
}

impl Comparison {
    fn build(&mut self) -> Vec<Line> {
        let (mut out, mut on) = (Vec::new(), Vec::new());
        match &self.found {
            Found::Structure(all, picked) => {
                let mut tables: Vec<&str> = Vec::new();
                all.iter().for_each(|d| if !tables.contains(&d.table.as_str()) { tables.push(&d.table) });
                for t in tables {
                    let open = !self.folded.contains(t);
                    let of: Vec<usize> = (0..all.len()).filter(|&i| all[i].table == t).collect();
                    out.push(Line { open: Some(open), checked: Some(of.iter().all(|&i| picked[i])), text: t.to_string().into(), note: of.len().to_string().into(), heading: true, ..Default::default() });
                    on.push(On::Table(t.into()));
                    for i in of.into_iter().filter(|_| open) {
                        out.push(structure_line(&all[i], picked[i]));
                        on.push(On::Difference(i));
                    }
                }
            }
            Found::Rows(_, r) => {
                for d in r.differences.iter().take(MAX_LINES) {
                    let (what, key, note) = match d {
                        RowDifference::Missing { key, row } => (tr("to add"), key, key_text(&row[key.len()..])),
                        RowDifference::Extra { key } => (tr("only here"), key, String::new()),
                        RowDifference::Changed { key, cells } => {
                            (tr("differs"), key, cells.iter().map(|(i, new, old)| format!("{}: {} → {}", r.columns[*i], text(old), text(new))).collect::<Vec<_>>().join(", "))
                        }
                    };
                    out.push(Line { text: format!("{} {what}", key_text(key)).into(), note: note.into(), warn: matches!(d, RowDifference::Extra { .. }), ..Default::default() });
                    on.push(On::Nothing);
                }
                if r.differences.len() > MAX_LINES {
                    out.push(Line { dim: true, text: trf("and {n} more, all in the script", &[("n", &(r.differences.len() - MAX_LINES).to_string())]).into(), ..Default::default() });
                    on.push(On::Nothing);
                }
            }
        }
        self.lines = on;
        out
    }

    fn refresh(&mut self, fresh: bool, cx: &mut Context<Workspace>) {
        let l = self.build();
        self.list.update(cx, |v, cx| if fresh { v.show(l, cx) } else { v.update_lines(l, cx) });
    }

    fn summary(&self) -> String {
        match &self.found {
            Found::Structure(d, _) if d.is_empty() => tr("The structure is the same").into(),
            Found::Structure(d, p) => trf("{n} differences, {picked} for the script", &[("n", &d.len().to_string()), ("picked", &p.iter().filter(|x| **x).count().to_string())]),
            Found::Rows(_, r) if r.differences.is_empty() => trf("All {n} rows are the same", &[("n", &r.same.to_string())]),
            Found::Rows(_, r) => trf("{n} rows differ, {same} are the same", &[("n", &r.differences.len().to_string()), ("same", &r.same.to_string())]),
        }
    }

    /// Enter, Space or a click on a line's box.
    fn check(&mut self, line: usize) {
        let Found::Structure(all, picked) = &mut self.found else { return };
        match self.lines.get(line) {
            Some(On::Difference(i)) => picked[*i] = !picked[*i],
            Some(On::Table(t)) => {
                let of: Vec<usize> = (0..all.len()).filter(|&i| all[i].table == *t).collect();
                let to = !of.iter().all(|&i| picked[i]);
                of.into_iter().for_each(|i| picked[i] = to);
            }
            _ => {}
        }
    }
}

/// Reads a side: its tables with their keys and indexes, or only the one named.
fn read(conn: &Conn, schema: &str, only: Option<&str>, cancel: &AtomicBool, mut progress: impl FnMut(usize, usize)) -> Result<Vec<Shape>, String> {
    let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
    // Not what the tree has: it may be from before a change.
    let mut s = db::introspect(c.as_mut())?.into_iter().find(|s| s.name == schema).ok_or_else(|| trf("There is no schema {schema}", &[("schema", schema)]))?;
    if let Some(t) = only {
        s.tables.retain(|x| x.name.eq_ignore_ascii_case(t));
    }
    sync::read(c.as_mut(), &s, cancel, &mut progress)
}

impl Workspace {
    pub(super) fn compare_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.db_model(window, cx);
        let (ids, names, chosen, table) = {
            let r = m.read(cx);
            let with_tables: Vec<usize> = (0..r.sources().len()).filter(|&i| r.sources()[i].driver.spec().sql).collect();
            let at = |di: &usize| with_tables.iter().position(|i| i == di);
            let mut chosen: Vec<usize> = r.chosen_sources().iter().filter_map(at).collect();
            if chosen.len() < 2 {
                let first = chosen.first().copied().unwrap_or(0);
                chosen = vec![first, (0..with_tables.len()).find(|i| *i != first).unwrap_or(first)];
            }
            (with_tables.iter().map(|&i| r.sources()[i].id.clone()).collect::<Vec<_>>(), with_tables.iter().map(|&i| r.source_name(i)).collect::<Vec<_>>(), chosen, r.selected_table().map(|t| t.2.name))
        };
        if ids.is_empty() {
            return;
        }
        let setup: Shared = Rc::new_cyclic(|me: &std::rc::Weak<RefCell<Setup>>| {
            let me = me.clone();
            let _model = cx.observe(&m, move |this: &mut Self, m, cx| {
                if let Some(s) = me.upgrade() {
                    this.compare_fill(&s, &m, cx);
                }
            });
            RefCell::new(Setup { ids, schemas: Default::default(), _model })
        });
        let mut items = Vec::new();
        for (i, (name, label)) in [("source", tr("Make like")), ("source", tr("What to change"))].into_iter().enumerate() {
            items.push(Item::choice((name, i), label, names.clone(), chosen[i], cx));
            items.push(Item::choice(("schema", i), tr("Schema"), Vec::new(), 0, cx));
        }
        items.push(Item::choice(("what", 0), tr("Compare"), vec![tr("The structure of all tables").into()], 0, cx));
        let go = setup.clone();
        let mut f = Form::new(tr("Compare Databases").into(), tr("Compare"), items, move |this, window, cx| this.compare_start(&go, window, cx), cx);
        f.note = tr("Finds what differs and writes a script that makes the second like the first. The script goes into a console; nothing is changed by itself.").into();
        let (on, model) = (setup.clone(), m.clone());
        f.changed = Rc::new(move |this, (what, i), cx| match what {
            "source" => this.compare_connect(&on, i, &model, cx),
            "schema" if i == 0 => this.compare_tables(&on, None, cx),
            _ => {}
        });
        self.open_form(f, window, cx);
        for i in 0..SIDES {
            self.compare_connect(&setup, i, &m, cx);
        }
        self.compare_tables(&setup, table.as_deref(), cx);
    }

    /// A data source was chosen for a side: connects it when it is not.
    fn compare_connect(&mut self, setup: &Shared, side: usize, m: &Entity<DbModel>, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        let id = setup.borrow().ids[f.choice(("source", side))].clone();
        setup.borrow_mut().schemas[side].clear();
        let connected = m.read(cx).index_of(&id).is_some_and(|di| m.read(cx).schemas(di).is_some());
        if !connected {
            m.update(cx, |m, cx| {
                if let Some(di) = m.index_of(&id) {
                    m.connect(di, After::Nothing, cx);
                }
            });
        }
        self.compare_fill(setup, m, cx);
    }

    /// Puts the schemas of the sides that are connected into their choices.
    fn compare_fill(&mut self, setup: &Shared, m: &Entity<DbModel>, cx: &mut Context<Self>) {
        let Some(f) = &mut self.form else { return };
        let mut first = false;
        for side in 0..SIDES {
            let mut s = setup.borrow_mut();
            if !s.schemas[side].is_empty() {
                continue;
            }
            let id = s.ids[f.choice(("source", side))].clone();
            let r = m.read(cx);
            let Some(schemas) = r.index_of(&id).and_then(|di| r.schemas(di)) else {
                f.set_options(("schema", side), vec![tr("(not connected)").into()]);
                continue;
            };
            s.schemas[side] = schemas.to_vec();
            f.set_options(("schema", side), schemas.iter().map(|s| s.name.clone()).collect());
            // The one a user mostly means.
            let database = r.index_of(&id).map(|di| r.sources()[di].database.clone()).unwrap_or_default();
            let at = schemas.iter().position(|s| ["public", "main", "dbo"].contains(&s.name.as_str()) || s.name == database).unwrap_or(0);
            f.set_choice(("schema", side), at);
            first |= side == 0;
        }
        if first {
            self.compare_tables(setup, None, cx);
        }
        cx.notify();
    }

    /// The tables of the first side, to compare the rows of one.
    fn compare_tables(&mut self, setup: &Shared, chosen: Option<&str>, cx: &mut Context<Self>) {
        let Some(f) = &mut self.form else { return };
        let s = setup.borrow();
        let tables: Vec<String> = s.schemas[0].get(f.choice(("schema", 0))).map(|s| s.tables.iter().filter(|t| t.kind == TableKind::Table).map(|t| t.name.clone()).collect()).unwrap_or_default();
        let at = chosen.and_then(|c| tables.iter().position(|t| t == c)).map_or(0, |i| i + 1);
        let options = std::iter::once(tr("The structure of all tables").to_string()).chain(tables.iter().map(|t| trf("The rows of {table}", &[("table", t)]))).collect();
        f.set_options(("what", 0), options);
        f.set_choice(("what", 0), at);
        cx.notify();
    }

    fn compare_start(&mut self, setup: &Shared, window: &mut Window, cx: &mut Context<Self>) {
        let s = setup.borrow();
        let Some(f) = &self.form else { return };
        let Some(m) = self.db_if_open() else { return };
        let mut sides = Vec::new();
        for i in 0..SIDES {
            let r = m.read(cx);
            let id = s.ids[f.choice(("source", i))].clone();
            let found = r.index_of(&id).and_then(|di| Some((di, r.connection(di)?, s.schemas[i].get(f.choice(("schema", i)))?)));
            let Some((di, (conn, cancel), schema)) = found else {
                return self.form_error(tr("Both data sources have to be connected first").into(), cx);
            };
            sides.push((id, r.source_name(di), conn, cancel, Side { driver: r.sources()[di].driver, schema: schema.name.clone() }));
        }
        let (Some(b), Some(a)) = (sides.pop(), sides.pop()) else { return };
        if a.0 == b.0 && a.4.schema == b.4.schema {
            return self.form_error(tr("These are the same schema of the same data source").into(), cx);
        }
        let table = f.choice(("what", 0)).checked_sub(1).and_then(|i| {
            let s = s.schemas[0].get(f.choice(("schema", 0)))?;
            s.tables.iter().filter(|t| t.kind == TableKind::Table).nth(i).map(|t| t.name.clone())
        });
        let title = match &table {
            None => format!("{} · {} → {} · {}", a.1, a.4.schema, b.1, b.4.schema),
            Some(t) => format!("{t}: {} → {}", a.1, b.1),
        };
        // Either side may be the one that is busy; two schemas of one source share a connection.
        let both = if a.0 == b.0 { a.3.clone() } else { a.3.clone().and(b.3.clone()) };
        let work = Work::new(tr("Reading both databases…").into(), 200, Some(both));
        let (stop, done, flag): (_, _, Arc<AtomicBool>) = (work.cancel.clone(), work.done.clone(), work.cancel.clone());
        self.form_work(work, cx);
        let (target, side) = (b.0.clone(), b.4.clone());
        let task = cx.background_executor().spawn(async move {
            let part = |from: u64| {
                let done = done.clone();
                move |i: usize, n: usize| done.store(from + (i * 100 / n.max(1)) as u64, Ordering::Relaxed)
            };
            let x = read(&a.2, &a.4.schema, table.as_deref(), &stop, part(0))?;
            let y = read(&b.2, &b.4.schema, table.as_deref(), &stop, part(100))?;
            let Some(t) = table else {
                let d = sync::structure(&x, &a.4, &y, &b.4);
                // What would delete something is left for the user to choose.
                let picked = d.iter().map(|d| !d.destroys()).collect();
                return Ok(Found::Structure(d, picked));
            };
            let (Some(x), Some(y)) = (x.first(), y.first()) else {
                return Err(trf("Only one of the databases has a table {table}", &[("table", &t)]));
            };
            let (key, columns) = sync::common(x, y)?;
            let rows = |conn: &Conn, side: &Side, s: &Shape| {
                let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
                sync::read_rows(c.as_mut(), &side.schema, &s.name, &columns)
            };
            let ra = rows(&a.2, &a.4, x)?;
            if stop.load(Ordering::Relaxed) {
                return Err(tr("Cancelled").into());
            }
            let rb = rows(&b.2, &b.4, y)?;
            let found = sync::data((x, a.4.driver, ra), (b.4.driver, rb), key, columns.clone());
            Ok(Found::Rows(y.name.clone(), found))
        });
        cx.spawn_in(window, async move |this, cx| {
            let r = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.form_works(&flag) {
                    return;
                }
                match r {
                    // The statement a cancel stops fails with the words of its database.
                    Err(_) if flag.load(Ordering::Relaxed) => this.form_error(tr("Cancelled").into(), cx),
                    Err(e) => this.form_error(e, cx),
                    Ok(found) => {
                        this.close_form(window, cx);
                        this.show_comparison(title, target, side, found, window, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn show_comparison(&mut self, title: String, target: String, side: Side, found: Found, window: &mut Window, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        let list = cx.new(|_| ReportList::new(focus.clone(), 0.));
        cx.subscribe(&list, |this, _, e: &ReportEvent, cx| {
            let Some(c) = &mut this.db_reports.comparison else { return };
            match e {
                ReportEvent::Fold(i) => {
                    if let Some(On::Table(t)) = c.lines.get(*i).cloned() {
                        if !c.folded.remove(&t) {
                            c.folded.insert(t);
                        }
                    }
                }
                ReportEvent::Check(i) | ReportEvent::Open(i) => c.check(*i),
                _ => return,
            }
            c.refresh(false, cx);
            cx.notify();
        })
        .detach();
        let mut c = Comparison { title, list, focus: focus.clone(), target, side, found, folded: HashSet::new(), lines: Vec::new() };
        c.refresh(true, cx);
        self.db_reports.comparison = Some(c);
        self.show_db_report(Shown::Comparison, cx);
        window.focus(&focus);
    }

    /// Writes the script into the console of the database it is for. Running it is the user's.
    pub(super) fn write_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = &self.db_reports.comparison else { return };
        let statements: Vec<String> = match &c.found {
            Found::Structure(all, picked) => all.iter().zip(picked).filter(|(_, on)| **on).flat_map(|(d, _)| d.sql.clone()).collect(),
            Found::Rows(table, r) => r.statements(&c.side, table),
        };
        if statements.is_empty() {
            return self.show_toast(tr("Nothing is chosen for the script").into(), false, cx);
        }
        let m = self.db_model(window, cx);
        let Some(c) = &self.db_reports.comparison else { return };
        let script = format!("-- {}\n{}", c.title.replace(['\r', '\n'], " "), sync::script(statements));
        let Some(di) = m.read(cx).index_of(&c.target) else {
            return self.show_toast(tr("The data source was deleted").into(), true, cx);
        };
        self.open_console(di, window, cx);
        self.insert_statement(&script, None, cx);
        self.focus_editor(window, cx);
        self.status = tr("The script is in the console: look through it before you run it").into();
        cx.notify();
    }

    pub(super) fn render_comparison(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(c) = &self.db_reports.comparison else { return div().into_any_element() };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .track_focus(&c.focus)
            .child(
                div()
                    .h(ui_px(36.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .text_size(ui_px(12.))
                    .text_color(Theme::text_muted())
                    .child(div().flex_1().min_w_0().one_line().child(format!("{} · {}", c.title, c.summary())))
                    .child(ui_kit::button("comparison-script", tr("Write Script into Console"), true, true).h(ui_px(24.)).on_click(cx.listener(|this, _, window, cx| this.write_comparison(window, cx)))),
            )
            .child(div().flex_1().min_h_0().child(c.list.clone()))
            .into_any_element()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn comparison_for_smoke(&self, cx: &gpui::App) -> Option<(String, Vec<String>)> {
        let c = self.db_reports.comparison.as_ref()?;
        Some((c.summary(), c.list.read(cx).lines().iter().map(|l| format!("{}{} | {}", if l.checked == Some(false) { "- " } else { "" }, l.text, l.note)).collect()))
    }
}
