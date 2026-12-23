//! `LITEBRISK_IDE_SMOKE_MIGRATIONS=1` on an empty trusted folder, with a Python that has
//! alembic in `LITEBRISK_IDE_SMOKE_PYTHON`: lists the migrations of a project with two heads,
//! shows the SQL of one, applies it and rolls it back; then Django's with a `manage.py` that
//! answers as Django does. Exits with code 1 on a failed check. `=list` and `=sql` stop there.

use super::sql::wait;
use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, Window};
use std::path::Path;

const ENV: &str = "from alembic import context\nfrom sqlalchemy import create_engine\nprint('noise of env.py')\nif context.is_offline_mode():\n    context.configure(url='sqlite:///app.db', literal_binds=True)\n    with context.begin_transaction():\n        context.run_migrations()\nelse:\n    with create_engine('sqlite:///app.db').connect() as c:\n        context.configure(connection=c)\n        with context.begin_transaction():\n            context.run_migrations()\n";
const TEMPLATE: &str = "\"\"\"${message}\"\"\"\nrevision = ${repr(up_revision)}\ndown_revision = ${repr(down_revision)}\nbranch_labels = None\ndepends_on = None\ndef upgrade(): pass\ndef downgrade(): pass\n";
/// Django is not on every machine: what `manage.py shell -c` and `sqlmigrate` print there.
const MANAGE: &str = r#"import os, sys
os.environ.setdefault("DJANGO_SETTINGS_MODULE", "site.settings")
# django
if sys.argv[1] == "shell":
    print("\x02litebrisk-migrations:" + '{"migrations": [{"id": "shop.0002_b", "group": "shop", "name": "0002_b", "parents": ["shop.0001_a"], "file": null, "head": true}, {"id": "shop.0001_a", "group": "shop", "name": "0001_a", "parents": [], "file": null, "head": false}], "current": ["shop.0001_a"], "error": null}')
else:
    print("-- " + " ".join(sys.argv[1:]))
"#;

fn project(root: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(root.join("migrations/versions"))?;
    std::fs::write(root.join("alembic.ini"), "[alembic]\nscript_location = migrations\n")?;
    std::fs::write(root.join("migrations/env.py"), ENV)?;
    std::fs::write(root.join("migrations/script.py.mako"), TEMPLATE)?;
    std::fs::write(root.join("manage.py"), MANAGE)?;
    for (id, down, name) in [("a1", "None", "перша"), ("b2", "'a1'", "orders"), ("c3", "'b2'", "left"), ("d4", "'b2'", "right")] {
        let text = format!(
            "\"\"\"{name}\"\"\"\nfrom alembic import op\nimport sqlalchemy as sa\nrevision = '{id}'\ndown_revision = {down}\ndef upgrade():\n    op.create_table('t_{id}', sa.Column('id', sa.Integer))\ndef downgrade():\n    op.drop_table('t_{id}')\n"
        );
        std::fs::write(root.join(format!("migrations/versions/{id}.py")), text)?;
    }
    Ok(())
}

impl Workspace {
    pub(in crate::workspace) fn migrations_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_MIGRATIONS").unwrap_or_default();
        if let Err(e) = project(&self.root) {
            eprintln!("smoke-migrations: FAIL the project: {e}");
            std::process::exit(1);
        }
        platform::trust::set_restricted(true);
        self.show_migrations(window, cx);
        platform::trust::set_restricted(false);
        let refused = self.migrations_for_smoke(0, cx).is_some_and(|l| l.is_err()) && !self.root.join("app.db").exists();
        self.migrations_read(0, cx);
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-migrations: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let press = |cx: &mut AsyncWindowContext, keys: &str| {
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press(keys, window, cx));
            };
            let list = |cx: &mut AsyncWindowContext, ix: usize| this.update(cx, |t, cx| t.migrations_for_smoke(ix, cx)).ok().flatten().unwrap_or(Err("not read".into()));
            let step = |cx: &mut AsyncWindowContext, ix: usize, line: usize| {
                let _ = this.update_in(cx, |t, window, cx| t.migration_step_for_smoke(ix, line, window, cx));
            };
            let sql = |t: &Workspace| t.form.as_ref().map(|f| f.code.clone()).unwrap_or_default();
            let state = |id: &'static str, state: &'static str| {
                move |t: &Workspace, cx: &gpui::App| t.migrations_for_smoke(0, cx).is_some_and(|l| l.is_ok_and(|l| l.iter().any(|l| l.starts_with(id) && l.contains(&format!("| {state} |")))))
            };

            check(refused, "no Python runs in a project that is not trusted");
            wait(&this, cx, |t, cx| t.migrations_for_smoke(0, cx).is_some()).await;
            let l = list(cx, 0);
            check(l.as_ref().is_ok_and(|l| l.len() == 5 && l[0].contains("c3") && l[0].contains("d4") && l[4].starts_with("a1 перша") && l[4].contains("not applied")), &format!("the chain and its two heads: {l:?}"));
            if mode == "list" {
                return;
            }
            // The second one from the end: orders.
            step(cx, 0, 3);
            check(wait(&this, cx, |t, _| sql(t).contains("CREATE TABLE t_b2")).await, &format!("the SQL is shown first: {:?}", this.update(cx, |t, _| sql(t))));
            if mode == "sql" {
                return;
            }
            press(cx, "enter");
            check(this.update(cx, |t, cx| t.form.is_none() && !state("b2", "applied")(t, cx)).unwrap_or(false), "Enter alone cancels");
            step(cx, 0, 3);
            press(cx, "shift-tab enter");
            check(wait(&this, cx, state("b2", "applied")).await, &format!("applied up to b2: {:?}", list(cx, 0)));
            check(state_of(&list(cx, 0), "c3") == "not applied", "and no further");
            step(cx, 0, 4);
            check(wait(&this, cx, |t, _| sql(t).contains("DROP TABLE t_b2")).await, "the SQL of a roll back");
            press(cx, "shift-tab enter");
            check(wait(&this, cx, state("b2", "not applied")).await, "rolled back to a1");

            let _ = this.update(cx, |t, cx| t.migrations_read(1, cx));
            wait(&this, cx, |t, cx| t.migrations_for_smoke(1, cx).is_some()).await;
            let l = list(cx, 1);
            check(l.as_ref().is_ok_and(|l| l.len() == 3 && l[1].starts_with("0002_b") && l[1].contains("not applied")), &format!("Django's by app: {l:?}"));
            step(cx, 1, 1);
            check(wait(&this, cx, |t, _| sql(t).contains("sqlmigrate shop 0002_b")).await, "Django's SQL");
            press(cx, "escape");
            eprintln!("smoke-migrations: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}

fn state_of(l: &Result<Vec<String>, String>, id: &str) -> String {
    l.iter().flatten().find(|l| l.starts_with(id)).and_then(|l| l.split(" | ").nth(2)).unwrap_or_default().to_string()
}
