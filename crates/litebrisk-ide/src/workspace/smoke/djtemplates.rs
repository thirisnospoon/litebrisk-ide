//! `LITEBRISK_IDE_SMOKE_DJTEMPLATES=1` on an empty folder: completion in Django templates. A
//! small project is written, then text is typed the way the keyboard does: `{%` closes
//! itself, tags, template names, URL names, variables and filters are offered and inserted,
//! and a Python string completes a template name. Exits with code 1 on a failed check.
//! `=hold` stops with the variables' list open.

use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use std::path::PathBuf;
use std::time::Duration;

const FILES: &[(&str, &str)] = &[
    ("manage.py", "import os\nos.environ.setdefault('DJANGO_SETTINGS_MODULE', 'mysite.settings')\n"),
    ("mysite/settings.py", "ROOT_URLCONF = \"mysite.urls\"\n"),
    ("mysite/urls.py", "from django.urls import include, path\n\nurlpatterns = [\n    path(\"polls/\", include(\"polls.urls\")),\n]\n"),
    (
        "polls/urls.py",
        "from django.urls import path\n\nfrom . import views\n\napp_name = \"polls\"\nurlpatterns = [\n    path(\"\", views.index, name=\"index\"),\n    path(\"<int:pk>/\", views.detail, name=\"detail\"),\n]\n",
    ),
    (
        "polls/views.py",
        "from django.shortcuts import render\n\n\ndef index(request):\n    return render(request, \"polls/index.html\", {\"latest_questions\": [], \"title\": \"Polls\"})\n\n\ndef detail(request, pk):\n    return render(request, )\n",
    ),
    ("polls/templates/base.html", "<html>{% block content %}{% endblock %}</html>\n"),
    ("polls/templates/polls/index.html", "\n"),
    ("polls/templates/polls/detail.html", "\n"),
];

/// Types `text` at the caret of the active editor and gives the list that opened.
async fn typed(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, text: &str) -> Vec<String> {
    // One update per character: each sees the editor as the previous one left it.
    for c in text.chars() {
        let _ = this.update(cx, |t, cx| {
            if let Some(ed) = t.active_editor().cloned() {
                ed.update(cx, |e, cx| e.type_for_smoke(c.encode_utf8(&mut [0; 4]), cx));
            }
        });
    }
    cx.background_executor().timer(Duration::from_millis(500)).await;
    this.update(cx, |t, cx| {
        let Some(ed) = t.active_editor() else { return Vec::new() };
        ed.read(cx).completion_labels_for_smoke()
    })
    .unwrap_or_default()
}

/// Accepts the item `label` and gives the text of the caret's line, with `¦` at the caret.
fn accept(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, label: &str) -> String {
    this.update(cx, |t, cx| {
        let Some(ed) = t.active_editor().cloned() else { return String::new() };
        ed.update(cx, |e, cx| {
            if !e.select_completion_for_smoke(label) {
                return format!("no {label}");
            }
            e.accept_completion(false, cx);
            let (line, col) = e.caret_line_col();
            let mut chars: Vec<char> = e.buffer.line(line).trim_end_matches(['\r', '\n']).chars().collect();
            chars.insert(col.min(chars.len()), '¦');
            chars.into_iter().collect()
        })
    })
    .unwrap_or_default()
}

fn caret_to(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, after: &str) {
    let _ = this.update(cx, |t, cx| {
        if let Some(ed) = t.active_editor().cloned() {
            ed.update(cx, |e, _| {
                let text = e.text_string();
                if let Some(i) = text.rfind(after) {
                    e.buffer.set_caret(text[..i + after.len()].chars().count(), false);
                }
            });
        }
    });
}

impl Workspace {
    pub(in crate::workspace) fn django_templates_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        for (rel, text) in FILES {
            let p: PathBuf = root.join(rel);
            let _ = p.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(p, text);
        }
        self.scan_web(None, cx);
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_DJTEMPLATES").as_deref() == Ok("hold");
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-djtemplates: {what}: {}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            for _ in 0..50 {
                bg.timer(Duration::from_millis(100)).await;
                if this.update(cx, |t, _| t.web.index.as_ref().is_some_and(|i| i.routes.len() == 2)).unwrap_or(false) {
                    break;
                }
            }
            let _ = this.update_in(cx, |t, w, cx| t.open_file(&root.join("polls/templates/polls/index.html"), w, cx));
            bg.timer(Duration::from_millis(500)).await;

            let l = typed(&this, cx, "{% ").await;
            check(l.iter().any(|t| t == "extends") && l.iter().any(|t| t == "csrf_token"), &format!("tags after {{%: {} offered", l.len()));
            let l = typed(&this, cx, "ext").await;
            check(l == ["extends"], &format!("narrowed: {l:?}"));
            let line = accept(&this, cx, "extends");
            check(line == "{% extends¦ %}", &format!("the tag is closed: {line}"));
            let l = typed(&this, cx, " \"").await;
            check(l == ["base.html", "polls/detail.html"], &format!("template names: {l:?}"));
            let line = accept(&this, cx, "base.html");
            check(line == "{% extends \"base.html¦\" %}", &format!("inserted: {line}"));

            caret_to(&this, cx, "%}");
            let _ = typed(&this, cx, "\n{% url '").await;
            let l = typed(&this, cx, "det").await;
            check(l == ["polls:detail"], &format!("a URL name by its last part: {l:?}"));
            let line = accept(&this, cx, "polls:detail");
            check(line == "{% url 'polls:detail¦' %}", &format!("inserted: {line}"));

            caret_to(&this, cx, "%}");
            let _ = typed(&this, cx, "\n{% for q in ").await;
            let l = typed(&this, cx, "l").await;
            check(l.first().is_some_and(|v| v == "latest_questions"), &format!("the view's variables: {l:?}"));
            let _ = accept(&this, cx, "latest_questions");
            caret_to(&this, cx, "latest_questions %}");
            let l = typed(&this, cx, "{{ q").await;
            check(l.is_empty(), "a name typed in full needs no list");
            let l = typed(&this, cx, "|tr").await;
            check(l.iter().any(|f| f == "truncatechars"), &format!("filters: {l:?}"));
            let line = accept(&this, cx, "truncatechars");
            check(line == "{% for q in latest_questions %}{{ q|truncatechars¦ }}" || line == "{% for q in latest_questions %}{{ q|truncatechars¦}}", &format!("no brackets after a filter: {line}"));
            caret_to(&this, cx, "}}");
            let l = typed(&this, cx, "{% e").await;
            check(l.first().is_some_and(|t| t == "empty") && l.iter().any(|t| t == "endfor"), &format!("the open tag's end first: {l:?}"));
            let _ = accept(&this, cx, "endfor");
            if hold {
                caret_to(&this, cx, "latest_questions %}");
                let _ = typed(&this, cx, "\n<h1>{{ t").await;
                return;
            }

            let _ = this.update_in(cx, |t, w, cx| t.open_file(&root.join("polls/views.py"), w, cx));
            bg.timer(Duration::from_millis(500)).await;
            caret_to(&this, cx, "render(request, ");
            let l = typed(&this, cx, "\"").await;
            check(l == ["base.html", "polls/detail.html", "polls/index.html"], &format!("template names in Python: {l:?}"));
            let _ = typed(&this, cx, "polls/d").await;
            let line = accept(&this, cx, "polls/detail.html");
            check(line == "    return render(request, \"polls/detail.html¦\")", &format!("inserted: {line}"));
            eprintln!("smoke-djtemplates: done");
            std::process::exit(i32::from(failed));
        })
        .detach();
    }
}
