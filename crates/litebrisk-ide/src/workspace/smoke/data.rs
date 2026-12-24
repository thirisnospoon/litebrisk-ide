//! `LITEBRISK_IDE_SMOKE_DATA=1` on an empty folder whose name may have a space: files as trees
//! and tables, paths, conversions between formats, two tables compared, the steps of a chain (on
//! a stand-in for pandas) and a production database. Exits with code 1 on a failed check.
//! `=tree`, `split`, `table`, `diff`, `xml`, `compare`, `chain`, `ask` and `production` stop
//! there, for screenshots; `=big` opens the file named by `LITEBRISK_IDE_SMOKE_DATA_FILE`.

use super::sql::{sqlite, wait, SHOP};
use crate::tree_view::Mode;
use crate::workspace::table_compare_ui::Source;
use crate::workspace::{Tab, Workspace};
use datatree::path::{self, Style};
use datatree::Format;
use gpui::{AsyncWindowContext, Context, Entity, WeakEntity, Window};
use keymap::Action;
use std::path::Path;
use std::time::{Duration, Instant};

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAAb0lEQVR42u3PQQkAAAgEsItlEfsn8CoYwK+wB5b0lEXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxcXFxbsWv1uAAf0Gg9sAAAAASUVORK5CYII=";

fn orders() -> String {
    let status = ["paid", "new", "sent", "returned"];
    let city = ["Київ", "Львів", "Zürich", "東京"];
    let one = |i: usize| {
        format!(
            "    {{ \"id\": {}, \"placed\": \"2026-0{}-1{}T09:30:00Z\", \"customer\": {{ \"name\": \"Customer {i}\", \"city\": \"{}\" }}, \"total\": {}.50, \"status\": \"{}\", \"gift\": {} }}",
            1000 + i,
            1 + i % 9,
            i % 10,
            city[i % 4],
            20 + i * 7 % 300,
            status[i % 4],
            i.is_multiple_of(5)
        )
    };
    let rows: Vec<String> = (0..60).map(one).collect();
    format!(
        "{{\n  // Comments stay where they are.\n  \"shop\": \"Книгарня «Північ»\",\n  \"site\": \"https://example.com/shop?lang=uk\",\n  \"opened\": 1767225600,\n  \"theme\": {{ \"accent\": \"#e07a5f\", \"paper\": \"rgb(244, 241, 222)\", \"dark\": false }},\n  \"logo\": \"data:image/png;base64,{PNG}\",\n  \"limits\": {{ \"big\": 123456789012345678901234567890, \"small\": 1e-400, \"none\": null }},\n  \"about\": \"{}\",\n  \"twice\": {{ \"again\": true, \"again\": false }},\n  \"orders\": [\n{}\n  ]\n}}\n",
        "A long text about the shop, its people and its books. ".repeat(12).trim_end(),
        rows.join(",\n")
    )
}

const FEED: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- A catalogue -->\n<catalog xmlns=\"urn:books\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" updated=\"2026-05-01\">\n  <book id=\"b1\" lang=\"uk\"><dc:title>Тіні забутих предків</dc:title><price currency=\"UAH\">320</price></book>\n  <book id=\"b2\" lang=\"en\"><dc:title>Emma</dc:title><price currency=\"GBP\">9.50</price></book>\n  <note>Read <b>this</b> first &amp; then <i>that</i>.</note>\n  <script><![CDATA[if (a < b) { go(); }]]></script>\n</catalog>\n";

const CHAIN: &str = "import pandas as pd\n\n\ndef mine(d):\n    return d\n\n\nout = (\n    df.query('n > 1')  # the big ones\n    .groupby('city')\n    .agg({'n': 'sum'})\n)\nlost = df.head(2).pipe(mine)\ndf.head(1).to_csv('written.csv')\n";

type This = WeakEntity<Workspace>;

async fn open(this: &This, cx: &mut AsyncWindowContext, p: &Path) -> bool {
    let _ = this.update_in(cx, |t, window, cx| t.open_file(p, window, cx));
    let p = p.to_path_buf();
    wait(this, cx, move |t, cx| t.active_path(cx) == Some(p.as_path()) && t.active_tree(cx).is_none_or(|v| v.read(cx).smoke_ready(cx))).await
}

fn act(this: &This, cx: &mut AsyncWindowContext, a: Action) {
    let _ = this.update_in(cx, |t, window, cx| t.dispatch(a, window, cx));
}

fn press(this: &This, cx: &mut AsyncWindowContext, keys: &str) {
    let _ = this.update_in(cx, |t, window, cx| t.smoke_press(keys, window, cx));
}

async fn settle(this: &This, cx: &mut AsyncWindowContext) -> bool {
    cx.background_executor().timer(Duration::from_millis(60)).await;
    wait(this, cx, |t, cx| t.active_tree(cx).is_none_or(|v| v.read(cx).smoke_ready(cx))).await
}

/// Goes to a path of the active tree and says which one is chosen then.
async fn go(this: &This, cx: &mut AsyncWindowContext, to: &str) -> String {
    let _ = this.update(cx, |t, cx| {
        let v = t.active_tree(cx)?;
        let steps = path::read(to, v.read(cx).format)?;
        v.update(cx, |v, cx| v.go_to_path(&steps, cx));
        Some(())
    });
    chosen(this, cx)
}

fn chosen(this: &This, cx: &mut AsyncWindowContext) -> String {
    this.update(cx, |t, cx| t.active_tree(cx).map(|v| path::write(&v.read(cx).path(), v.read(cx).own_style()))).ok().flatten().unwrap_or_default()
}

fn text(this: &This, cx: &mut AsyncWindowContext) -> String {
    this.update(cx, |t, cx| t.active_editor().map(|e| e.read(cx).text_string())).ok().flatten().unwrap_or_default()
}

/// Types over what the field with the keys has.
fn type_over(this: &This, cx: &mut AsyncWindowContext, s: &str) {
    let _ = this.update_in(cx, |t, window, cx| t.smoke_type(s, window, cx));
}

fn first_line(this: &This, cx: &mut AsyncWindowContext) -> Vec<String> {
    this.update(cx, |t, cx| {
        let v = t.active_table(cx)?;
        let g = v.read(cx).grid().read(cx);
        let f = g.file()?;
        Some((0..f.names.len()).filter_map(|c| f.shown(0, c)).collect())
    })
    .ok()
    .flatten()
    .unwrap_or_default()
}

fn compared(t: &Workspace) -> Option<Entity<crate::table_compare_view::CompareView>> {
    t.all_tabs().filter_map(|t| if let Tab::Compare(v) = t { Some(v.clone()) } else { None }).last()
}

fn chain(t: &Workspace) -> Option<Entity<crate::chain_view::ChainView>> {
    match t.active.and_then(|i| t.tabs.get(i))? {
        Tab::Chain(v) => Some(v.clone()),
        _ => None,
    }
}

impl Workspace {
    pub(in crate::workspace) fn data_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_DATA").unwrap_or_default();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-data: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            if mode == "big" {
                return big(&this, cx).await;
            }
            let write = |name: &str, text: &str| {
                let p = root.join(name);
                if let Err(e) = std::fs::write(&p, text) {
                    eprintln!("smoke-data: FAIL cannot write {name}: {e}");
                    std::process::exit(1);
                }
                p
            };
            let wants = |m: &str| mode == "1" || mode == m;

            // --- The tree of a file ---------------------------------------------------------
            if ["1", "tree", "split", "table", "diff"].contains(&mode.as_str()) {
                let source = orders();
                let file = write("дані shop.json", &source);
                check(open(&this, cx, &file).await, "a JSON file with comments opens");
                act(&this, cx, Action::ToggleDataTree);
                check(settle(&this, cx).await, "its tree");
                check(go(&this, cx, "$.orders[3].customer.city").await == "$.orders[3].customer.city", "a path is found");
                if mode == "tree" {
                    go(&this, cx, "$.theme.accent").await;
                    let _ = this.update_in(cx, |t, window, cx| t.active_tree(cx).map(|v| v.update(cx, |v, cx| v.run(crate::tree_view::Do::Panel, window, cx))));
                    return;
                }
                if mode == "split" || mode == "table" {
                    let m = if mode == "split" { Mode::Split } else { Mode::Table };
                    let _ = this.update_in(cx, |t, window, cx| t.active_tree(cx).map(|v| v.update(cx, |v, cx| v.set_mode(m, window, cx))));
                    return;
                }
                // The value panel: a picture written in Base64.
                go(&this, cx, "$.logo").await;
                press(&this, cx, "space");
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let facts = this.update(cx, |t, cx| t.active_tree(cx).and_then(|v| v.read(cx).smoke_facts())).ok().flatten();
                check(facts.as_ref().is_some_and(|f| f.1), &format!("a picture in Base64: {:?}", facts.map(|f| f.0)));
                press(&this, cx, "space");
                go(&this, cx, "$.orders[3].customer.city").await;
                // The value alone changes, and one Undo brings it back.
                press(&this, cx, "enter");
                type_over(&this, cx, "Одеса \"порт\"");
                press(&this, cx, "enter");
                check(settle(&this, cx).await, "the tree follows an edit");
                let want = source.replacen("東京", "Одеса \\\"порт\\\"", 1);
                check(text(&this, cx) == want, "only the edited value changed in the text");
                check(chosen(&this, cx) == "$.orders[3].customer.city", "the edited value stays chosen");
                act(&this, cx, Action::Undo);
                settle(&this, cx).await;
                check(text(&this, cx) == source, "one Undo restores the text");
                // Big numbers and what is there twice stay as they are written.
                go(&this, cx, "$.limits.big").await;
                press(&this, cx, "f2");
                type_over(&this, cx, "huge");
                press(&this, cx, "enter");
                settle(&this, cx).await;
                check(text(&this, cx) == source.replacen("\"big\"", "\"huge\"", 1), "a key is renamed, its number of 30 digits untouched");
                act(&this, cx, Action::Undo);
                settle(&this, cx).await;
                go(&this, cx, "$.orders[59]").await;
                press(&this, cx, "delete");
                settle(&this, cx).await;
                let left = datatree::Tree::read(datatree::Source::Text(text(&this, cx).into()), Format::Json, &datatree::Job::default()).and_then(Result::ok);
                check(left.is_some_and(|t| path::follow(&t, &path::read("$.orders[58].id", Format::Json).unwrap_or_default()).is_ok() && path::follow(&t, &path::read("$.orders[59]", Format::Json).unwrap_or_default()).is_err()), "the last one of a list is deleted");
                act(&this, cx, Action::Undo);
                settle(&this, cx).await;
                check(text(&this, cx) == source, "and comes back");

                // As a table.
                go(&this, cx, "$.orders[3].customer.city").await;
                let _ = this.update_in(cx, |t, window, cx| t.active_tree(cx).map(|v| v.update(cx, |v, cx| v.set_mode(Mode::Table, window, cx))));
                check(wait(&this, cx, |t, cx| t.active_table(cx).is_some_and(|v| v.read(cx).is_ready())).await, "the list as a table");
                let line = first_line(&this, cx);
                check(line.iter().any(|c| c == "1000") && line.iter().any(|c| c.contains("Customer 0")), &format!("a row with the fields inside: {line:?}"));
                let _ = this.update_in(cx, |t, window, cx| t.active_tree(cx).map(|v| v.update(cx, |v, cx| v.set_mode(Mode::Tree, window, cx))));

                // Against another file.
                let other = write("other.yaml", "shop: Another\nopened: 1767225600\nnew: [1, 2]\n");
                let _ = this.update(cx, |t, cx| t.active_tree(cx).map(|v| t.compare_tree(&v, &other, cx)));
                check(wait(&this, cx, |t, cx| t.active_tree(cx).is_some_and(|v| v.read(cx).smoke_differences().is_some())).await, "compared with a YAML file");
                let n = this.update(cx, |t, cx| t.active_tree(cx).and_then(|v| v.read(cx).smoke_differences())).ok().flatten().unwrap_or_default();
                check(n > 5, &format!("{n} differences"));
                if mode == "diff" {
                    return;
                }

                // The path at the caret of the text, in each style.
                act(&this, cx, Action::ToggleDataTree);
                let _ = this.update_in(cx, |t, window, cx| t.go_to_data_path(&path::read("/orders/2/total", Format::Json).unwrap_or_default(), window, cx));
                let at = this.update(cx, |t, cx| t.active_editor().cloned().map(|e| t.data_crumbs(&e, cx))).ok().flatten().unwrap_or_default();
                check(path::write(&at, Style::Pointer) == "/orders/2/total", "a JSON Pointer moves the caret");
                check(path::write(&at, Style::Python) == "[\"orders\"][2][\"total\"]" || path::write(&at, Style::Python).ends_with("[\"orders\"][2][\"total\"]"), &format!("the Python expression: {}", path::write(&at, Style::Python)));
                act(&this, cx, Action::CopyDataPath);
                // Not the clipboard: other programs hold it now and then.
                let copied = this.update(cx, |t, _| t.status.clone()).unwrap_or_default();
                check(copied.contains("$.orders[2].total"), &format!("Copy Path: {copied:?}"));
            }

            // --- XML ------------------------------------------------------------------------
            if wants("xml") {
                let file = write("каталог.xml", FEED);
                check(open(&this, cx, &file).await, "an XML file opens");
                act(&this, cx, Action::ToggleDataTree);
                settle(&this, cx).await;
                let at = go(&this, cx, "/catalog/book[2]/price/@currency").await;
                check(at == "/catalog/book[2]/price/@currency", &format!("an XPath: {at}"));
                if mode == "xml" {
                    return;
                }
                press(&this, cx, "enter");
                type_over(&this, cx, "\"<&");
                press(&this, cx, "enter");
                settle(&this, cx).await;
                let t = text(&this, cx);
                check(t.contains("currency=\"&quot;&lt;&amp;\"") && t.contains("Read <b>this</b> first &amp; then"), "an attribute is written with its entities, the rest untouched");
            }

            // --- What is unusual --------------------------------------------------------------
            if mode == "1" {
                for (name, body) in [("empty.json", String::new()), ("broken.json", "{\"a\": [1, 2, {\"b\": tru".into()), ("deep.json", "[".repeat(100_000)), ("lone.json", "42".into())] {
                    let file = write(name, &body);
                    let opened = open(&this, cx, &file).await;
                    act(&this, cx, Action::ToggleDataTree);
                    let ready = settle(&this, cx).await;
                    press(&this, cx, "down down right right end");
                    check(opened && ready && text(&this, cx) == body, &format!("{name} is shown and not changed"));
                }
                let file = root.join("broken.json");
                open(&this, cx, &file).await;
                write("broken.json", "{\"a\": \"changed outside\"}");
                let seen = wait(&this, cx, |t, cx| t.active_tree(cx).is_some_and(|v| v.read(cx).tree().is_some_and(|t| t.problems.first.is_empty()))).await;
                check(seen, "a file changed on the disk is read again");

                // Formats into each other.
                let file = write("conf.json", "{\n  \"name\": \"жук\",\n  \"port\": 8080,\n  \"tags\": [\"a\", \"b\"]\n}\n");
                open(&this, cx, &file).await;
                let _ = this.update_in(cx, |t, window, cx| t.active_editor().cloned().map(|e| t.convert_format(Format::Json, Format::Toml, e, window, cx)));
                let made = root.join("conf.toml");
                wait(&this, cx, |t, cx| t.active_path(cx) == Some(made.as_path())).await;
                let toml = text(&this, cx);
                check(toml.contains("port = 8080") && toml.contains("name = \"жук\""), &format!("JSON into TOML: {toml:?}"));
                let _ = this.update_in(cx, |t, window, cx| t.active_editor().cloned().map(|e| t.convert_format(Format::Toml, Format::Yaml, e, window, cx)));
                let made = root.join("conf.yaml");
                wait(&this, cx, |t, cx| t.active_path(cx) == Some(made.as_path())).await;
                let yaml = text(&this, cx);
                check(yaml.contains("port: 8080") && yaml.contains("name: жук"), &format!("TOML into YAML: {yaml:?}"));
            }

            // --- Two tables -------------------------------------------------------------------
            if wants("compare") {
                let a = write("ціни old.csv", "id,name,price,old\n1,Чай,10,x\n2,Coffee,20,x\n3,\"Milk, 1 l\",30,x\n4,Sugar,5,x\n");
                let b = write("ціни new.csv", "name;id;price;vat\nCoffee;2;22;1\nЧай;1;10.0;1\nSugar;4;5;1\nSalt;5;3;1\n");
                let _ = this.update_in(cx, |t, window, cx| t.compare_two(Source::File(a), Source::File(b), window, cx));
                check(wait(&this, cx, |t, cx| compared(t).is_some_and(|v| v.read(cx).is_ready(cx))).await, "two CSV files are compared");
                let sum = this.update(cx, |t, cx| compared(t).map(|v| (v.read(cx).summary(), v.read(cx).notes()))).ok().flatten().unwrap_or_default();
                check(sum.0 == "2 changed, 1 added, 1 removed, 1 the same", &format!("by the key: {sum:?}"));
                check(sum.1.iter().any(|n| n.contains("old")) && sum.1.iter().any(|n| n.contains("vat")), "columns only one has are named");
                let _ = this.update(cx, |t, cx| compared(t).map(|v| v.update(cx, |v, cx| v.set_options(true, true, cx))));
                cx.background_executor().timer(Duration::from_millis(100)).await;
                wait(&this, cx, |t, cx| compared(t).is_some_and(|v| v.read(cx).is_ready(cx))).await;
                let sum = this.update(cx, |t, cx| compared(t).map(|v| v.read(cx).summary())).ok().flatten().unwrap_or_default();
                check(sum == "1 changed, 1 added, 1 removed, 2 the same", &format!("numbers by value: {sum}"));
                if mode == "compare" {
                    return;
                }
                let gone = root.join("gone.csv");
                let _ = this.update_in(cx, |t, window, cx| t.compare_two(Source::File(gone.clone()), Source::File(gone), window, cx));
                cx.background_executor().timer(Duration::from_millis(500)).await;
                check(this.update(cx, |t, _| t.all_tabs().filter(|t| matches!(t, Tab::Compare(_))).count()).ok() == Some(1), "a file that is gone opens nothing");
            }

            // --- The steps of a chain ---------------------------------------------------------
            if wants("chain") {
                write("pandas.py", include_str!("fake_pandas.py"));
                let file = write("chain.py", CHAIN);
                open(&this, cx, &file).await;
                if !wait(&this, cx, |t, cx| t.interpreter(cx).is_some()).await {
                    eprintln!("smoke-data: no Python here: the steps of a chain are not checked");
                } else {
                    let at = |cx: &mut AsyncWindowContext, what: &str| {
                        let at = CHAIN.find(what).unwrap_or(0);
                        let _ = this.update_in(cx, |t, window, cx| {
                            if let Some(e) = t.active_editor().cloned() {
                                e.update(cx, |e, cx| e.go_to_byte(at, cx));
                            }
                            t.focus_editor(window, cx);
                        });
                    };
                    at(cx, "groupby");
                    act(&this, cx, Action::ShowChainSteps);
                    check(this.update(cx, |t, _| t.all_tabs().all(|t| !matches!(t, Tab::Chain(_)))).unwrap_or(false), "without live values nothing starts");
                    let code = "import pandas as pd\ndef mine(d):\n    return d\n\ndf = pd.DataFrame({'city': ['Київ', 'Львів', 'Київ', 'Одеса'], 'n': [1, 2, 30, 4]})";
                    let _ = this.update(cx, |t, cx| t.python_console_queue(crate::workspace::console_ui::Snippet { value: None, code: code.into(), file: "<console>".into(), line: 0 }, cx));
                    check(wait(&this, cx, |t, _| t.pyc.as_ref().is_some_and(|p| p.vars.iter().any(|v| v.name == "df"))).await, "a table in the Python Console");
                    let ready = async |cx: &mut AsyncWindowContext| wait(&this, cx, |t, cx| chain(t).is_some_and(|v| v.read(cx).is_ready(cx) || !v.read(cx).gave().is_empty() || v.read(cx).failure().is_some())).await;
                    act(&this, cx, Action::ShowChainSteps);
                    ready(cx).await;
                    let gave = this.update(cx, |t, cx| chain(t).map(|v| (v.read(cx).gave().to_vec(), v.read(cx).failure().map(str::to_string)))).ok().flatten().unwrap_or_default();
                    let sizes: Vec<_> = gave.0.iter().map(|g| (g.size, g.groups)).collect();
                    check(sizes == [(Some((4, 2)), None), (Some((3, 2)), None), (None, Some(3)), (Some((3, 1)), None)], &format!("rows and columns after each step: {sizes:?} {:?}", gave.1));
                    if mode == "chain" {
                        let _ = this.update(cx, |t, cx| chain(t).map(|v| v.update(cx, |v, cx| v.select(1, cx))));
                        return;
                    }
                    let notes = |cx: &mut AsyncWindowContext, i: usize| this.update(cx, |t, cx| chain(t).map(|v| v.read(cx).note(i).0)).ok().flatten().unwrap_or_default();
                    open(&this, cx, &file).await;
                    at(cx, "pipe");
                    act(&this, cx, Action::ShowChainSteps);
                    ready(cx).await;
                    let n = notes(cx, 2);
                    check(n.contains("mine"), &format!("a function of the user is not called unasked: {n}"));
                    let _ = this.update(cx, |t, cx| chain(t).map(|v| v.update(cx, |_, cx| cx.emit(crate::chain_view::ChainEvent::Run(true)))));
                    check(wait(&this, cx, |t, cx| chain(t).is_some_and(|v| v.read(cx).gave().get(2).is_some_and(|g| g.size == Some((2, 2))))).await, "asked for, it is");
                    open(&this, cx, &file).await;
                    at(cx, "to_csv");
                    act(&this, cx, Action::ShowChainSteps);
                    ready(cx).await;
                    let n = notes(cx, 2);
                    check(n.contains("to_csv") && !root.join("written.csv").exists(), &format!("a file is not written: {n}"));
                }
            }

            // --- A production database --------------------------------------------------------
            if ["1", "ask", "production"].contains(&mode.as_str()) {
                let made = sqlite(&root, "shop", SHOP).and_then(|mut a| {
                    a.production = Some(true);
                    let mut read = a.clone();
                    (read.id, read.name, read.production, read.read_only) = ("smoke-read".into(), "reporting".into(), None, true);
                    let mut looks = a.clone();
                    (looks.id, looks.name, looks.production) = ("smoke-looks".into(), "shop-prod".into(), None);
                    db::save_sources(&root, &[a, read, looks]).map_err(|e| e.to_string())
                });
                check(made.is_ok(), &format!("data sources: {made:?}"));
                let Ok(m) = this.update_in(cx, |t, window, cx| t.db_model(window, cx)) else { return };
                let r = Self::run_on(&this, cx, "smoke-shop", "select count(*) from orders").await;
                check(r.as_ref().is_ok_and(|r| r[0][0].as_deref() == Some("3")), &format!("reading asks nothing: {r:?}"));
                let _ = this.update_in(cx, |t, window, cx| {
                    let di = m.read(cx).index_of("smoke-shop").unwrap_or(0);
                    t.open_console(di, window, cx);
                    t.insert_statement("update orders set status = 'sent' where total > 100", None, cx);
                });
                cx.background_executor().timer(Duration::from_millis(500)).await;
                if mode == "production" {
                    return;
                }
                act(&this, cx, Action::ExecuteQuery);
                check(wait(&this, cx, |t, _| t.form.is_some()).await, "a change asks first");
                let asked = wait(&this, cx, |t, _| t.form.as_ref().is_some_and(|f| f.note.contains('2'))).await;
                let note = this.update(cx, |t, _| t.form.as_ref().map(|f| (f.note.clone(), f.warning.clone().unwrap_or_default()))).ok().flatten().unwrap_or_default();
                check(asked && note.1.contains("shop.db"), &format!("the question has the number of rows and the database: {note:?}"));
                if mode == "ask" {
                    return;
                }
                press(&this, cx, "escape");
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let sent = "select count(*) from orders where status = 'sent'";
                let r = Self::run_on(&this, cx, "smoke-shop", sent).await;
                check(r.as_ref().is_ok_and(|r| r[0][0].as_deref() == Some("0")), &format!("Esc changes nothing: {r:?}"));
                // Off the screen's thread: the connection of a read-only data source.
                let root = root.clone();
                let refused = cx
                    .background_executor()
                    .spawn(async move {
                        let ds = db::load_sources(&root).0.into_iter().find(|d| d.id == "smoke-read")?;
                        let mut c = db::connect(&ds, "", &root, None).ok()?;
                        let reads = db::execute(c.as_mut(), "select 1", 1).1.is_none();
                        Some((reads, db::execute(c.as_mut(), "delete from orders", 1).1.is_some()))
                    })
                    .await;
                check(refused == Some((true, true)), &format!("a read-only data source reads and refuses to change: {refused:?}"));
                let _ = Self::run_on(&this, cx, "smoke-looks", "select 1").await;
                let guess = m.read_with(cx, |m, _| m.guessed().map(|d| d.id.clone())).ok().flatten();
                check(guess.as_deref() == Some("smoke-looks"), &format!("one that looks like production is asked about: {guess:?}"));
            }
            eprintln!("smoke-data: {}", if failed { "FAILED" } else { "all checks passed" });
            std::process::exit(failed as i32);
        })
        .detach();
    }
}

/// How long a large file takes as a tree, and how long the screen waits.
async fn big(this: &This, cx: &mut AsyncWindowContext) {
    let file = std::path::PathBuf::from(std::env::var_os("LITEBRISK_IDE_SMOKE_DATA_FILE").unwrap_or_default());
    let size = std::fs::metadata(&file).map(|m| m.len() >> 20).unwrap_or(0);
    let _ = this.update_in(cx, |t, window, cx| t.open_file(&file, window, cx));
    wait(this, cx, |t, cx| t.active_big().is_some_and(|v| v.read(cx).smoke_idle())).await;
    crate::stall::reset();
    let t0 = Instant::now();
    act(this, cx, Action::ToggleDataTree);
    let mut ok = false;
    for _ in 0..1200 {
        cx.background_executor().timer(Duration::from_millis(100)).await;
        ok = this.update(cx, |t, cx| t.active_tree(cx).is_some_and(|v| v.read(cx).smoke_ready(cx))).unwrap_or(false);
        if ok {
            break;
        }
    }
    eprintln!("smoke-data: {} {size} MB as a tree in {:.1} s, worst UI stall {:?}", if ok { "ok" } else { "FAIL" }, t0.elapsed().as_secs_f32(), crate::stall::worst());
    crate::stall::reset();
    for keys in ["end", "home", "right", "down", "right", "end", "pagedown", "home"] {
        press(this, cx, keys);
        cx.background_executor().timer(Duration::from_millis(150)).await;
    }
    let (ms, during) = crate::stall::worst();
    eprintln!("smoke-data: {} moving in it: worst UI stall {ms} ms {during}", if ms < 300 { "ok" } else { "FAIL" });
    if std::env::var_os("LITEBRISK_IDE_SMOKE_DATA_HOLD").is_none() {
        std::process::exit((!ok || ms >= 300) as i32);
    }
}
