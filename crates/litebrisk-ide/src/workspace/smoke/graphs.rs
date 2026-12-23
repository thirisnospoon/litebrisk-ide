//! `LITEBRISK_IDE_SMOKE_GRAPHS=1` on an empty folder: the database diagram and the project
//! map. Makes a small database, one with 200 tables, and a project with an import cycle;
//! clicks, drags and zooms with real mouse messages, exports, and prints how long a frame of
//! 200 tables takes to paint. Exits with code 1 on a failed check. `=hold` stops at the small
//! diagram, `=big` at the 200 tables, `=map` at the project diagram, for screenshots.

use super::sql::{sqlite, SHOP};
use super::win_input::{click, post, wheel, Mouse};
use crate::graph_view::GraphView;
use crate::workspace::{Entity, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use std::time::Duration;

const FILES: &[(&str, &str)] = &[
    ("main.py", "from app import models\nfrom app.services import pay\n"),
    ("app/__init__.py", ""),
    ("app/models.py", "from app.services import pay\n"),
    ("app/services/__init__.py", ""),
    ("app/services/pay.py", "from app import models\nfrom app.services import mail\n"),
    ("app/services/mail.py", "import smtplib\n"),
    ("tests/test_pay.py", "from app.services.pay import x\n"),
];

async fn drawn(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext) -> Option<(Vec<String>, usize)> {
    for _ in 0..300 {
        let got = this.update(cx, |t, cx| t.active_graph().and_then(|g| g.read(cx).drawn_for_smoke())).ok().flatten();
        if got.is_some() {
            // Painted once: the places on the screen are known.
            cx.background_executor().timer(Duration::from_millis(400)).await;
            return got;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    None
}

fn graph(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext) -> Option<Entity<GraphView>> {
    this.update(cx, |t, _| t.active_graph().cloned()).ok().flatten()
}

impl Workspace {
    /// Where an item of the open graph is, in physical pixels.
    fn graph_point(&self, title: &str, window: &Window, cx: &gpui::App) -> Option<(f32, f32)> {
        let (x, y) = self.active_graph()?.read(cx).point_for_smoke(title)?;
        Some((x * window.scale_factor(), y * window.scale_factor()))
    }

    pub(in crate::workspace) fn graphs_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut big = String::new();
        for i in 0..200 {
            let refs = if i > 0 { format!(", parent_id integer references table_{}(id)", i / 3) } else { String::new() };
            big.push_str(&format!("create table table_{i}(id integer primary key, name text, created_at text{refs}, other integer references table_{}(id));", (i * 7) % 200));
        }
        let made = sqlite(&self.root, "shop", SHOP)
            .and_then(|a| Ok(vec![a, sqlite(&self.root, "big", &big)?]))
            .and_then(|all| db::save_sources(&self.root, &all).map_err(|e| e.to_string()));
        if let Err(e) = made {
            eprintln!("smoke-graphs: FAIL the databases: {e}");
            std::process::exit(1);
        }
        for (path, text) in FILES {
            let path = self.root.join(path);
            let _ = path.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(path, text);
        }
        let stage = std::env::var("LITEBRISK_IDE_SMOKE_GRAPHS").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-graphs: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            pause(1500).await;
            let act = |cx: &mut AsyncWindowContext, a: Action| {
                let _ = this.update_in(cx, |t, window, cx| t.dispatch(a, window, cx));
            };
            let press = |cx: &mut AsyncWindowContext, keys: &str| {
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press(keys, window, cx));
            };
            let at = |cx: &mut AsyncWindowContext, title: &str| this.update_in(cx, |t, window, cx| t.graph_point(title, window, cx)).ok().flatten().unwrap_or_default();
            let state = |cx: &mut AsyncWindowContext| this.update(cx, |t, cx| t.active_graph().map(|g| g.read(cx).state_for_smoke())).ok().flatten().unwrap_or_default();

            // The data source is the first row of the tree; the diagram connects it.
            act(cx, Action::ToggleDatabaseWindow);
            press(cx, "ctrl-alt-shift-u");
            let (tables, edges) = drawn(&this, cx).await.unwrap_or_default();
            check(tables.len() == 5 && edges == 2, &format!("the tables of the source with {edges} relations: {tables:?}"));
            if stage == "hold" {
                return;
            }
            let (x, y) = at(cx, "orders");
            post(Mouse::Move, x, y, false);
            pause(200).await;
            let foot = state(cx).3;
            check(foot.contains("customers") && foot.contains("order_items"), &format!("the mouse shows the relations: {foot}"));
            click(x, y);
            pause(300).await;
            check(this.update(cx, |t, cx| t.db_if_open().and_then(|m| m.read(cx).selected_for_smoke())).ok().flatten().is_some_and(|k| k.ends_with("t:orders")), "a click goes to the table in the tree");
            let before = state(cx);
            wheel(x, y, 120);
            for _ in 0..20 {
                pause(100).await;
                if state(cx).0 > before.0 {
                    break;
                }
            }
            let zoomed = state(cx);
            let moved = at(cx, "orders");
            check(zoomed.0 > before.0 && (moved.0 - x).abs() < 3. && (moved.1 - y).abs() < 3., "the wheel zooms at the mouse");
            post(Mouse::Down, x, y, false);
            post(Mouse::Move, x + 60., y + 30., true);
            post(Mouse::Up, x + 60., y + 30., false);
            pause(300).await;
            let panned = state(cx);
            check(panned.1 .0 > zoomed.1 .0 + 10. && panned.2 == zoomed.2, "a drag moves the picture and is not a click");
            if let Some(g) = graph(&this, cx) {
                let _ = this.update(cx, |_, cx| g.update(cx, |g, cx| g.toggle_around_for_smoke(cx)));
                let (near, _) = drawn(&this, cx).await.unwrap_or_default();
                check(near.len() == 3 && !near.iter().any(|t| t == "audit"), &format!("only the neighbours: {near:?}"));
                let _ = this.update(cx, |_, cx| g.update(cx, |g, cx| g.toggle_around_for_smoke(cx)));
                drawn(&this, cx).await;
                for (name, png) in [("tables.svg", false), ("tables.png", true)] {
                    let to = this.update(cx, |t, _| t.root.join(name)).unwrap_or_default();
                    let _ = this.update(cx, |_, cx| g.update(cx, |g, cx| g.write_for_smoke(to.clone(), png, cx)));
                    while this.update(cx, |_, cx| g.read(cx).exporting_for_smoke()).unwrap_or(false) {
                        pause(100).await;
                    }
                    let bytes = std::fs::read(&to).unwrap_or_default();
                    let ok = if png { bytes.starts_with(b"\x89PNG") && bytes.len() > 5_000 } else { String::from_utf8_lossy(&bytes).contains(">customers</text>") };
                    check(ok, &format!("{name}: {} bytes", bytes.len()));
                }
            }
            act(cx, Action::Find);
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(e) = t.focused_editor(window, cx) {
                    e.update(cx, |e, cx| e.type_for_smoke("AUD", cx));
                }
            });
            press(cx, "enter");
            pause(300).await;
            check(state(cx).2.is_some_and(|s| s.ends_with("audit")), "Enter in the search goes to the table");
            let before = state(cx).1;
            press(cx, "escape");
            press(cx, "left");
            check(state(cx).1 .0 > before.0, "Esc leaves the search, the arrows move the picture");

            let _ = this.update(cx, |t, cx| t.db_if_open().map(|m| m.update(cx, |m, cx| m.select_source_for_smoke("smoke-big", cx))));
            let t0 = std::time::Instant::now();
            act(cx, Action::ToggleDatabaseWindow);
            press(cx, "ctrl-alt-shift-u");
            let (tables, edges) = drawn(&this, cx).await.unwrap_or_default();
            check(tables.len() == 200, &format!("{} tables, {edges} relations after {} ms", tables.len(), t0.elapsed().as_millis()));
            if stage == "big" {
                return;
            }
            let (x, y) = at(cx, "table_0");
            let mut frames = Vec::new();
            for i in 0..21 {
                post(Mouse::Move, x + i as f32, y, false);
                wheel(x, y, if i % 2 == 0 { 120 } else { -120 });
                pause(40).await;
                if let Some(g) = graph(&this, cx) {
                    frames.push(this.update(cx, |_, cx| g.read(cx).painted_for_smoke()).unwrap_or_default());
                }
            }
            frames.sort();
            // The slowest is the first at a new zoom: its glyphs are rasterized.
            let ms = |d: Option<&Duration>| d.map_or(0., |d| d.as_secs_f32() * 1000.);
            let (usual, worst) = (ms(frames.get(frames.len() / 2)), ms(frames.last()));
            check(usual > 0. && usual < 16. && worst < 33., &format!("a frame of 200 tables is painted in {usual:.1} ms, the slowest in {worst:.1} ms"));

            let entries = this.update(cx, |t, _| (t.diagram_entries(&t.root.join("app")).is_some(), t.diagram_entries(&t.root.join("data")).is_some())).ok();
            check(entries == Some((true, false)), "the Project tree offers a diagram where there is code");
            let _ = this.update_in(cx, |t, window, _| window.focus(&t.tree_focus));
            press(cx, "ctrl-alt-shift-u");
            let (files, edges) = drawn(&this, cx).await.unwrap_or_default();
            check(files.len() == FILES.len() && edges == 6, &format!("the files of the project, {edges} links: {files:?}"));
            let alerts = this.update(cx, |t, cx| t.active_graph().map(|g| g.read(cx).alerts_for_smoke())).ok().flatten().unwrap_or_default();
            check(alerts == ["models.py", "pay.py"], &format!("the import cycle is marked: {alerts:?}"));
            if stage == "map" {
                return;
            }
            let (x, y) = at(cx, "mail.py");
            click(x, y);
            pause(600).await;
            let open = this.update(cx, |t, cx| t.active_editor().and_then(|e| e.read(cx).path.clone())).ok().flatten();
            check(open.is_some_and(|p| p.ends_with("app/services/mail.py")), "a click opens the file");
            eprintln!("smoke-graphs: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
