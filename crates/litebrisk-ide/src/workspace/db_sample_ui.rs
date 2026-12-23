//! Generate Sample Data: plausible rows for the selected table, shown before they are
//! inserted.

use super::db_form_ui::{Form, Item, Work};
use super::Workspace;
use db::sample::{self, Rules};
use gpui::{Context, Window};
use i18n::{tr, trf};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;

const SHOWN_ROWS: usize = 5;

type Shared = Rc<RefCell<Option<Rules>>>;

/// Digits are the seed itself; any other text makes one, the same each time.
fn seed(text: &str) -> u64 {
    text.trim().parse().unwrap_or_else(|_| text.trim().bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)))
}

impl Workspace {
    pub(super) fn sample_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.db_model(window, cx);
        let Some((di, schema, table)) = m.read(cx).selected_table() else { return };
        let Some((conn, _)) = m.read(cx).connection(di) else { return };
        let Some(driver) = m.read(cx).driver(di) else { return };
        let source = m.read(cx).sources()[di].id.clone();
        let rules: Shared = Rc::default();
        let items = vec![Item::text("count", tr("Rows"), "100", "", cx), Item::text("seed", tr("Seed"), "1", "", cx)];
        let (go, name) = (rules.clone(), table.name.clone());
        let done = move |this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| this.sample_start(&go, &source, &name, window, cx);
        let mut f = Form::new(trf("Sample Data for {table}", &[("table", &table.name)]), tr("Insert"), items, done, cx);
        f.note = tr("Reading the table…").into();
        if !driver.spec().transactions {
            f.warning = Some(trf("{database} has no transactions: when this ends half-way, the rows inserted until then stay.", &[("database", driver.title())]));
        }
        let on = rules.clone();
        f.changed = Rc::new(move |this, _, cx| this.sample_preview(&on, cx));
        self.open_form(f, window, cx);
        self.warn_of_production(di, cx);
        let task = cx.background_executor().spawn(async move {
            let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
            sample::rules(c.as_mut(), &schema, &table.name, &table.columns)
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                // The dialog may be closed, or another one may be open.
                if Rc::strong_count(&rules) == 1 {
                    return;
                }
                let note = match &r {
                    Ok(r) if r.automatic.is_empty() => String::new(),
                    Ok(r) => trf("The database fills these itself: {columns}", &[("columns", &r.automatic.join(", "))]),
                    Err(_) => String::new(),
                };
                if let Some(f) = &mut this.form {
                    f.note = note;
                }
                match r {
                    Err(e) => this.form_error(e, cx),
                    Ok(r) => {
                        *rules.borrow_mut() = Some(r);
                        this.sample_preview(&rules, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn sample_preview(&mut self, rules: &Shared, cx: &mut Context<Self>) {
        let (Some(f), Some(r)) = (&mut self.form, &*rules.borrow()) else { return };
        let count = f.text("count").parse().unwrap_or(0).min(SHOWN_ROWS);
        let rows: Result<Vec<_>, String> = r.rows(seed(&f.text("seed"))).take(count).collect();
        match rows {
            Ok(rows) => f.table = Some((r.columns(), rows)),
            Err(e) => f.error = Some(e),
        }
        cx.notify();
    }

    fn sample_start(&mut self, rules: &Shared, source: &str, table: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(f), Some(r)) = (&self.form, rules.borrow().clone()) else { return };
        let count = match f.text("count").parse::<usize>() {
            Ok(n) if (1..=sample::MAX_ROWS).contains(&n) => n,
            _ => return self.form_error(trf("Enter a number of rows from 1 to {n}", &[("n", &sample::MAX_ROWS.to_string())]), cx),
        };
        let seed = seed(&f.text("seed"));
        let m = self.db_model(window, cx);
        let Some((conn, cancel)) = m.read(cx).index_of(source).and_then(|di| m.read(cx).connection(di)) else {
            return self.form_error(tr("Not connected. Connect in the Database tool window.").into(), cx);
        };
        let work = Work::new(tr("Inserting…").into(), count as u64, Some(cancel));
        let (stop, done, flag) = (work.cancel.clone(), work.done.clone(), work.cancel.clone());
        self.form_work(work, cx);
        let table = table.to_string();
        let task = cx.background_executor().spawn(async move {
            let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
            sample::fill(c.as_mut(), &r, seed, count, &stop, &mut |n| done.store(n as u64, Ordering::Relaxed))
        });
        cx.spawn_in(window, async move |this, cx| {
            let r = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.form_works(&flag) {
                    return;
                }
                match r {
                    Err(e) => this.form_error(e, cx),
                    Ok(n) => {
                        this.close_form(window, cx);
                        this.show_toast(trf("{n} rows inserted into {table}", &[("n", &n.to_string()), ("table", &table)]), false, cx);
                    }
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn seeds() {
        assert_eq!(super::seed(" 42 "), 42);
        assert!(super::seed("spring") == super::seed("spring") && super::seed("spring") != super::seed("autumn"));
    }
}
