//! `LITEBRISK_IDE_SMOKE_DOCS=1` (on an empty scratch folder): documents in tabs, tables in
//! Markdown, export and print pages, translations and templates. Writes small files of each
//! kind and checks: a workbook opens as a table with its sheets, a broken one says so, Word
//! and PowerPoint open as text, Parquet without a package for it names them; Tab, Enter and a
//! paste in a Markdown table, its handles, one step to undo; HTML of code and of a notebook,
//! its Markdown and Python, a PDF when a Chromium browser is there; a value written from the
//! table of translations into a closed and into an open file, and undone; a template rendered
//! with sample data, its error line, a stopped endless one. The interpreter is
//! `LITEBRISK_IDE_SMOKE_PYTHON` (with Jinja2; without pyarrow). `=sheet`, `=word`, `=slides`,
//! `=table`, `=translations`, `=template` stay open on that step for `scripts/ui-shot.ps1`.
//! Prints `smoke-docs:` lines; exits 1 on a failure.

use crate::workspace::{Tab, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action as A;
use serde_json::json;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn check(ok: bool, what: &str, got: impl std::fmt::Debug) {
    if ok {
        eprintln!("smoke-docs: ok {what}");
    } else {
        eprintln!("smoke-docs: FAIL {what}: {got:?}");
        std::process::exit(1);
    }
}

fn package(to: &Path, files: &[(&str, &str)]) {
    let mut w = zip::ZipWriter::new(std::fs::File::create(to).expect("a new package"));
    for (name, body) in files {
        w.start_file(*name, zip::write::SimpleFileOptions::default()).expect("a file in it");
        w.write_all(body.as_bytes()).expect("its text");
    }
    w.finish().expect("the package closed");
}

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const SHEET: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

fn workbook(to: &Path) {
    let mut rows = String::from("<row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>Місто</t></is></c><c r=\"B1\" t=\"inlineStr\"><is><t>Population</t></is></c></row>");
    for (i, (city, n)) in [("Kyiv", 2952000), ("Lviv", 717000), ("東京", 13960000), ("Roma", 2873000)].iter().enumerate() {
        rows.push_str(&format!("<row r=\"{0}\"><c r=\"A{0}\" t=\"inlineStr\"><is><t>{city}</t></is></c><c r=\"B{0}\"><v>{n}</v></c></row>", i + 2));
    }
    let sheet = |rows: &str| format!("<worksheet xmlns=\"{SHEET}\"><sheetData>{rows}</sheetData></worksheet>");
    package(
        to,
        &[
            ("[Content_Types].xml", "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"/>"),
            ("xl/workbook.xml", &format!("<workbook xmlns=\"{SHEET}\" xmlns:r=\"{REL}\"><sheets><sheet name=\"Cities\" sheetId=\"1\" r:id=\"rId1\"/><sheet name=\"Other\" sheetId=\"2\" r:id=\"rId2\"/></sheets></workbook>")),
            ("xl/_rels/workbook.xml.rels", &format!("<Relationships xmlns=\"{RELS}\"><Relationship Id=\"rId1\" Type=\"{REL}/worksheet\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"rId2\" Type=\"{REL}/worksheet\" Target=\"worksheets/sheet2.xml\"/></Relationships>")),
            ("xl/worksheets/sheet1.xml", &sheet(&rows)),
            ("xl/worksheets/sheet2.xml", &sheet("<row r=\"1\"><c r=\"A1\"><v>42</v></c></row>")),
        ],
    );
}

fn letter(to: &Path) {
    let p = |style: &str, text: &str| format!("<w:p><w:pPr><w:pStyle w:val=\"{style}\"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>");
    let cell = |t: &str| format!("<w:tc><w:p><w:r><w:t>{t}</w:t></w:r></w:p></w:tc>");
    let table = format!("<w:tbl><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>", cell("Item"), cell("Price"), cell("Tea"), cell("3"));
    let body = format!("{}{}{table}{}", p("Heading1", "Quarterly report"), p("Normal", "Everything went well, на диво."), p("Normal", "The end."));
    package(
        to,
        &[
            ("[Content_Types].xml", "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"/>"),
            ("_rels/.rels", &format!("<Relationships xmlns=\"{RELS}\"><Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"word/document.xml\"/></Relationships>")),
            ("word/styles.xml", &format!("<w:styles xmlns:w=\"{WORD}\"><w:style w:type=\"paragraph\" w:styleId=\"Heading1\"><w:name w:val=\"heading 1\"/></w:style></w:styles>")),
            ("word/document.xml", &format!("<w:document xmlns:w=\"{WORD}\"><w:body>{body}</w:body></w:document>")),
        ],
    );
}

fn slides(to: &Path) {
    let (p, a) = ("http://schemas.openxmlformats.org/presentationml/2006/main", "http://schemas.openxmlformats.org/drawingml/2006/main");
    let slide = |title: &str, text: &str| {
        let shape = |kind: &str, t: &str| format!("<p:sp><p:nvSpPr><p:nvPr><p:ph type=\"{kind}\"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{t}</a:t></a:r></a:p></p:txBody></p:sp>");
        format!("<p:sld xmlns:p=\"{p}\" xmlns:a=\"{a}\"><p:cSld><p:spTree>{}{}</p:spTree></p:cSld></p:sld>", shape("title", title), shape("body", text))
    };
    package(
        to,
        &[
            ("[Content_Types].xml", "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"/>"),
            ("ppt/presentation.xml", &format!("<p:presentation xmlns:p=\"{p}\" xmlns:r=\"{REL}\"><p:sldIdLst><p:sldId id=\"256\" r:id=\"rId1\"/><p:sldId id=\"257\" r:id=\"rId2\"/></p:sldIdLst></p:presentation>")),
            ("ppt/_rels/presentation.xml.rels", &format!("<Relationships xmlns=\"{RELS}\"><Relationship Id=\"rId1\" Type=\"{REL}/slide\" Target=\"slides/slide1.xml\"/><Relationship Id=\"rId2\" Type=\"{REL}/slide\" Target=\"slides/slide2.xml\"/></Relationships>")),
            ("ppt/slides/slide1.xml", &slide("Plan", "First things first")),
            ("ppt/slides/slide2.xml", &slide("Results", "All done")),
        ],
    );
}

/// Asks until there is an answer, for 30 seconds.
async fn until<T>(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, what: &str, f: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) -> Option<T>) -> T {
    for _ in 0..300 {
        if let Ok(Some(v)) = this.update_in(cx, |t, window, cx| f(t, window, cx)) {
            return v;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    eprintln!("smoke-docs: FAIL {what}: no answer in 30 seconds");
    std::process::exit(1);
}

fn document(t: &Workspace, cx: &gpui::App) -> Option<String> {
    match t.active.and_then(|i| t.tabs.get(i)) {
        Some(Tab::Document(v)) => Some(v.read(cx).summary()).filter(|s| s != "loading"),
        _ => None,
    }
}

fn text(t: &Workspace, cx: &gpui::App) -> String {
    t.active_editor().map(|e| e.read(cx).text_string()).unwrap_or_default()
}

impl Workspace {
    fn open_smoke_file(&mut self, name: &str, body: &str, window: &mut Window, cx: &mut Context<Self>) -> PathBuf {
        let path = self.root.join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder made");
        std::fs::write(&path, body).expect("the file written");
        self.open_file(&path, window, cx);
        path
    }

    pub(in crate::workspace) fn docs_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_DOCS").unwrap_or_default();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let this = &this;
            let open = |cx: &mut AsyncWindowContext, p: PathBuf| {
                let _ = this.update_in(cx, |t, window, cx| t.open_file(&p, window, cx));
            };
            let all = !["word", "slides", "table", "translations", "template"].contains(&hold.as_str());

            // Documents.
            if all {
                workbook(&root.join("Книга 1.xlsx"));
                open(cx, root.join("Книга 1.xlsx"));
                let s = until(this, cx, "a workbook", |t, _, cx| document(t, cx)).await;
                check(s == "table 0 of [\"Cities\", \"Other\"], more: false", "a workbook is a table with its sheets", s);
                let rows = until(this, cx, "its rows", |t, _, cx| t.active_table(cx)?.read(cx).grid().read(cx).file().map(|f| (f.len(), f.names.clone(), f.header))).await;
                check(rows == (4, vec!["Місто".into(), "Population".into()], true), "the first row is the header", rows);
                if hold == "sheet" {
                    return;
                }
                let _ = this.update(cx, |t, cx| {
                    if let Some(Tab::Document(v)) = t.active.and_then(|i| t.tabs.get(i)) {
                        v.update(cx, |v, cx| v.smoke_sheet(1, cx));
                    }
                });
                until(this, cx, "the other sheet", |t, _, cx| document(t, cx).filter(|s| s.starts_with("table 1"))).await;
                check(true, "the other sheet opens", ());
                let broken = root.join("broken.xlsx");
                check(std::fs::write(&broken, "not a zip").is_ok(), "a broken file written", &broken);
                open(cx, broken);
                let s = until(this, cx, "a broken workbook", |t, _, cx| document(t, cx)).await;
                check(s.starts_with("problem: "), "a broken workbook says so", s);
                let parquet = root.join("data.parquet");
                check(std::fs::write(&parquet, "PAR1").is_ok(), "a Parquet file written", &parquet);
                open(cx, parquet);
                let s = until(this, cx, "a Parquet file", |t, _, cx| document(t, cx)).await;
                check(s.contains("pyarrow"), "Parquet names the packages it needs", s);
            }
            if all || hold == "word" {
                letter(&root.join("letter.docx"));
                open(cx, root.join("letter.docx"));
                let s = until(this, cx, "a letter", |t, _, cx| document(t, cx)).await;
                check(s == "text of 4 blocks", "a Word file is text", s);
                if hold == "word" {
                    return;
                }
            }
            if all || hold == "slides" {
                slides(&root.join("talk.pptx"));
                open(cx, root.join("talk.pptx"));
                let s = until(this, cx, "slides", |t, _, cx| document(t, cx)).await;
                check(s.starts_with("text of ") && s != "text of 0 blocks", "slides are text", s);
                if hold == "slides" {
                    return;
                }
            }

            // Tables in Markdown.
            if all || hold == "table" {
                let md = "# Cities\n\n| City | Note |\n|--|--|\n| 東京 | a \\| b |\n| Київ | 😀 |\n\nAfter\n";
                let _ = this.update_in(cx, |t, window, cx| {
                    t.open_smoke_file("tables.md", md, window, cx);
                    if let Some(e) = t.active_editor().cloned() {
                        e.update(cx, |e, _| {
                            let at = e.buffer.line_start(2) + 3;
                            e.buffer.set_caret(at, false);
                        });
                    }
                });
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let _ = this.update_in(cx, |t, window, cx| t.dispatch(A::EditorTab, window, cx));
                let s = this.update(cx, |t, cx| text(t, cx)).unwrap_or_default();
                check(s.contains("| City | Note   |\n| ---- | ------ |\n| 東京 | a \\| b |\n| Київ | 😀     |"), "Tab lines the table up", s);
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let n = this.update(cx, |t, cx| t.active_editor().map_or(0, |e| e.read(cx).table_handle_list().len())).unwrap_or(0);
                check(n == 3, "two columns and a row have handles", n);
                if hold == "table" {
                    return;
                }
                let _ = this.update_in(cx, |t, window, cx| {
                    for a in [A::EditorNewline, A::EditorNewline, A::EditorNewline] {
                        t.dispatch(a, window, cx);
                    }
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string("Рим\tx\nOslo\ty|z\n".into()));
                    t.dispatch(A::Paste, window, cx);
                });
                let s = this.update(cx, |t, cx| text(t, cx)).unwrap_or_default();
                check(s.contains("Oslo") && s.contains("y\\|z") && s.contains("Рим"), "Enter adds a row and a paste fills it", &s);
                let _ = this.update_in(cx, |t, window, cx| t.dispatch(A::Undo, window, cx));
                let s = this.update(cx, |t, cx| text(t, cx)).unwrap_or_default();
                check(!s.contains("Oslo") && !s.contains("Рим"), "the paste is one step to undo", s);
            }

            // Export.
            if all {
                let export = |cx: &mut AsyncWindowContext, a: A, to: PathBuf| {
                    let _ = this.update(cx, |t, cx| t.smoke_export(a, to, cx));
                };
                let _ = this.update_in(cx, |t, window, cx| t.open_smoke_file("код a.py", "def f():\n    return '<&я>'\n", window, cx));
                let html = root.join("out.html");
                export(cx, A::ExportToHtml, html.clone());
                let s = until(this, cx, "HTML of code", |_, _, _| std::fs::read_to_string(&html).ok()).await;
                check(s.contains("&lt;&amp;я&gt;") && s.contains("код a.py"), "HTML of code", s.len());
                if let Some(b) = dap::cdp::browser::find(None) {
                    let pdf = root.join("out.pdf");
                    export(cx, A::ExportToPdf, pdf.clone());
                    let s = until(this, cx, "a PDF", |t, _, _| std::fs::read(&pdf).ok().or_else(|| t.status.starts_with("Cannot").then(|| t.status.clone().into_bytes()))).await;
                    check(s.starts_with(b"%PDF"), &format!("a PDF by {}", dap::cdp::browser::label(&b)), String::from_utf8_lossy(&s[..s.len().min(300)]));
                } else {
                    eprintln!("smoke-docs: no Chromium browser, a PDF is not checked");
                }
                let nb = json!({"nbformat": 4, "nbformat_minor": 5, "metadata": {"language_info": {"name": "python"}}, "cells": [
                    {"cell_type": "markdown", "metadata": {}, "source": "# Report"},
                    {"cell_type": "code", "metadata": {}, "execution_count": 1, "source": "%matplotlib inline\nprint(1)", "outputs": [
                        {"output_type": "display_data", "metadata": {}, "data": {"text/html": "<table><tr><td>7</td></tr></table><script>evil()</script>"}},
                        {"output_type": "display_data", "metadata": {}, "data": {"image/png": "iVBORw0KGgo="}}]}]});
                let _ = this.update_in(cx, |t, window, cx| t.open_smoke_file("report.ipynb", &nb.to_string(), window, cx));
                for (a, name, has) in [
                    (A::ExportNotebookToHtml, "nb.html", "<td>7</td>"),
                    (A::ExportNotebookToMarkdown, "nb.md", "nb_files/"),
                    (A::ExportNotebookToPython, "nb.py", "# %matplotlib inline\nprint(1)"),
                ] {
                    let to = root.join(name);
                    export(cx, a, to.clone());
                    let s = until(this, cx, name, |_, _, _| std::fs::read_to_string(&to).ok()).await;
                    check(s.contains(has) && s.contains("Report") && !s.contains("evil"), name, s);
                }
            }

            // Translations.
            if all || hold == "translations" {
                let _ = this.update_in(cx, |t, window, cx| {
                    let dir = t.root.join("locales");
                    std::fs::create_dir_all(&dir).expect("the folder made");
                    let en = "{\n  \"menu\": {\n    \"open\": \"Open {file}\",\n    \"close\": \"Close\",\n    \"about\": \"About this application\"\n  }\n}\n";
                    for (l, s) in [
                        ("de", "{\r\n  \"menu\": {\r\n    \"open\": \"{file} öffnen\",\r\n    \"close\": \"Schließen\"\r\n  }\r\n}\r\n"),
                        ("uk", "{\n  \"menu\": {\n    \"open\": \"Відкрити\",\n    \"close\": \"Закрити\",\n    \"about\": \"Про програму\"\n  }\n}\n"),
                        ("ja", "{\n  \"menu\": {\n    \"open\": \"{file}を開く\",\n    \"close\": \"\",\n    \"about\": \"情報\"\n  }\n}\n"),
                    ] {
                        std::fs::write(dir.join(format!("{l}.json")), s).expect("the file written");
                    }
                    t.open_smoke_file("locales/en.json", en, window, cx);
                });
                until(this, cx, "the offer of a table", |t, _, _| t.active_translations()).await;
                let _ = this.update_in(cx, |t, window, cx| t.dispatch(A::ToggleTranslationsTable, window, cx));
                let cells = |k: &'static str| move |t: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| t.active_translations()?.read(cx).summary(k);
                // Columns by language: de, en, ja, uk.
                let (rows, open) = until(this, cx, "the table", cells("menu.open")).await;
                check(rows == 3 && open[3].placeholders.is_some() && open[0].placeholders.is_none(), "a lost placeholder is seen", open);
                let (_, about) = until(this, cx, "the table", cells("menu.about")).await;
                check(about[0].missing && !about[2].missing, "a missing text is seen", about);
                if hold == "translations" {
                    let _ = this.update_in(cx, |t, window, cx| {
                        if let Some(v) = t.active_translations() {
                            for k in ["down", "right", "right", "right", "up"] {
                                v.update(cx, |v, cx| v.key(&gpui::Keystroke::parse(k).expect("a key"), window, cx));
                            }
                        }
                    });
                    return;
                }
                let write = |cx: &mut AsyncWindowContext, column: usize, value: &'static str| {
                    let _ = this.update(cx, |t, cx| {
                        if let Some(v) = t.active_translations() {
                            v.update(cx, |v, cx| v.smoke_write("menu.about", column, value, cx));
                        }
                    });
                };
                write(cx, 0, "Über \"uns\"");
                let de = root.join("locales").join("de.json");
                let s = until(this, cx, "a new text", |_, _, _| std::fs::read_to_string(&de).ok().filter(|s| s.contains("about"))).await;
                check(s.contains("\"Schließen\",\r\n    \"about\": \"Über \\\"uns\\\"\"\r\n  }\r\n}\r\n"), "a new text goes to its place in a closed file", s);
                until(this, cx, "the table again", |t, _, cx| t.active_translations()?.read(cx).summary("menu.about").filter(|c| !c.1[0].missing)).await;
                let _ = this.update_in(cx, |t, window, cx| {
                    t.focus_editor(window, cx);
                    t.dispatch(A::Undo, window, cx);
                });
                let s = std::fs::read_to_string(&de).unwrap_or_default();
                check(!s.contains("about") && s.contains("Schließen"), "Undo in the table takes it back", s);
                until(this, cx, "the table again", |t, _, cx| t.active_translations()?.read(cx).summary("menu.about").filter(|c| c.1[0].missing)).await;
                write(cx, 1, "About us");
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let s = this.update(cx, |t, cx| text(t, cx)).unwrap_or_default();
                check(s.contains("\"about\": \"About us\"\n  }"), "an open file changes in its editor", s);
            }

            // Templates.
            let body = "<h1>{{ page.title }}</h1>\n<ul>{% for o in orders %}<li>{{ o.name|money }}</li>{% endfor %}</ul>\n<p>Дякуємо, {{ user.first_name }}!</p>\n";
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_smoke_file("templates/order.html", body, window, cx);
                t.dispatch(A::ToggleTemplatePreview, window, cx);
            });
            let outcome = |t: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| t.active_template()?.read(cx).outcome();
            let s = until(this, cx, "a template", outcome).await;
            check(s.as_ref().is_ok_and(|s| s.contains("<h1>title</h1>") && s.contains("<li>name</li><li>name</li>") && s.contains("filter:money")), "a template with made data", s);
            // The caret's line is found in the page, and a text of the page finds its line.
            let _ = this.update(cx, |t, cx| {
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.go_to_line(2, cx));
                }
            });
            let lit = until(this, cx, "the caret in the page", |t, _, cx| t.active_template().map(|v| v.read(cx).smoke_lit()).filter(|l| l == &[3])).await;
            check(lit == [3], "the text of the caret's line is shown in the page", lit);
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(v) = t.active_template() {
                    v.update(cx, |v, cx| v.smoke_click(2, window, cx));
                }
            });
            let line = until(this, cx, "the line of a click", |t, _, cx| t.active_editor().map(|e| e.read(cx).caret_line_col().0 + 1).filter(|l| *l == 2)).await;
            check(line == 2, "a click in the page opens the line in the template", line);
            if hold == "template" {
                return;
            }
            let data = |cx: &mut AsyncWindowContext, d: &'static str| {
                let _ = this.update(cx, |t, cx| {
                    if let Some(v) = t.active_template() {
                        v.update(cx, |v, cx| v.smoke_data(d, cx));
                    }
                });
            };
            data(cx, "{\"page\": {\"title\": \"<Замовлення>\"}}");
            let s = until(this, cx, "other data", |t, w, cx| outcome(t, w, cx).filter(|o| o.as_ref().is_ok_and(|s| s.contains("Замовлення")))).await;
            check(s.as_ref().is_ok_and(|s| s.contains("&lt;Замовлення&gt;") && s.contains("missing: orders,user.first_name")), "names without data are listed", s);
            let edit = |cx: &mut AsyncWindowContext, s: &'static str| {
                let _ = this.update(cx, |t, cx| {
                    if let Some(e) = t.active_editor().cloned() {
                        e.update(cx, |e, cx| {
                            let all = 0..e.buffer.len_chars();
                            e.buffer.replace_ranges(vec![(all, s.into())]);
                            cx.notify();
                        });
                    }
                });
            };
            edit(cx, "<p>\n{{ 1 / 0 }}\n");
            let s = until(this, cx, "an error", |t, w, cx| outcome(t, w, cx).filter(Result::is_err)).await;
            check(s.as_ref().is_err_and(|s| s.starts_with("Some(2) ZeroDivisionError")), "an error has its line", s);
            edit(cx, "{% for a in range(99999) %}{% for b in range(99999) %}{% endfor %}{% endfor %}");
            let s = until(this, cx, "an endless one", |t, w, cx| outcome(t, w, cx).filter(|o| o.as_ref().is_err_and(|s| s.starts_with("None")))).await;
            check(s.as_ref().is_err_and(|s| s.contains("15 seconds")), "an endless template is stopped", s);
            eprintln!("smoke-docs: done");
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
