//! Pages of HTML that Litebrisk IDE writes for the browser, to print and to keep: code with its
//! colors and line numbers, a Markdown document, a notebook with its outputs. A page has
//! everything in it and may load nothing (its content policy says so); nothing a project brings
//! runs there.

use crate::markdown_view::CodeLang;
use crate::theme::syntax_color;
use markdown::html::{escape, Writer};
use notebook::export::{data_uri, picture_type};
use notebook::Notebook;
use serde_json::Value;
use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use syntax::Highlight;

/// A picture larger than this stays out of a page.
const MAX_PICTURE: u64 = 20 << 20;

const KINDS: [Highlight; 19] = [
    Highlight::Keyword,
    Highlight::Function,
    Highlight::FunctionBuiltin,
    Highlight::Method,
    Highlight::Type,
    Highlight::String,
    Highlight::Escape,
    Highlight::Comment,
    Highlight::Number,
    Highlight::Constant,
    Highlight::ConstantBuiltin,
    Highlight::Property,
    Highlight::Decorator,
    Highlight::Operator,
    Highlight::Punctuation,
    Highlight::SelfParam,
    Highlight::Call,
    Highlight::KeywordArg,
    Highlight::FStringBrace,
];

fn class(h: Highlight) -> usize {
    KINDS.iter().position(|k| *k == h).unwrap_or(0)
}

/// What a page is made of.
pub enum Subject {
    /// Lines of a file, the first of them with this number.
    Code { path: PathBuf, title: String, first: usize, text: String, lang: Option<CodeLang> },
    Markdown { path: PathBuf, title: String, text: String },
    Notebook { path: PathBuf, title: String, notebook: Box<Notebook> },
}

impl Subject {
    pub fn title(&self) -> &str {
        match self {
            Subject::Code { title, .. } | Subject::Markdown { title, .. } | Subject::Notebook { title, .. } => title,
        }
    }
}

/// How the page is made.
#[derive(Clone)]
pub struct Options {
    /// The project: pictures come from files inside it only.
    pub root: PathBuf,
    /// Secrets as bullets, as in the editor (Hide Secrets).
    pub hide_secrets: bool,
    /// For paper: always in light colors.
    pub paper: bool,
    /// Opens the browser's print dialog.
    pub print: bool,
}

/// The lines of `text` as HTML with colors, secrets as bullets.
fn colored(text: &str, spans: &[(Range<usize>, Highlight)], path: Option<&Path>, hide: bool) -> Vec<String> {
    let pem = hide && text.contains("PRIVATE KEY-----");
    let (mut at, mut si) = (0, 0);
    let mut out = Vec::new();
    for line in text.split_inclusive('\n') {
        let shown = line.trim_end_matches(['\n', '\r']);
        let masked = if hide { crate::editor::masked(shown, path, pem) } else { shown.to_string() };
        let mut html = String::with_capacity(masked.len() + 32);
        let mut open: Option<Highlight> = None;
        for ((i, _), c) in shown.char_indices().zip(masked.chars()) {
            let pos = at + i;
            while spans.get(si).is_some_and(|s| s.0.end <= pos) {
                si += 1;
            }
            let kind = spans.get(si).filter(|s| s.0.contains(&pos)).map(|s| s.1);
            if kind != open {
                if open.is_some() {
                    html.push_str("</span>");
                }
                if let Some(k) = kind {
                    let _ = write!(html, "<span class=\"s{}\">", class(k));
                }
                open = kind;
            }
            match c {
                '<' => html.push_str("&lt;"),
                '>' => html.push_str("&gt;"),
                '&' => html.push_str("&amp;"),
                c if c.is_control() && c != '\t' => html.push('\u{fffd}'),
                c => html.push(c),
            }
        }
        if open.is_some() {
            html.push_str("</span>");
        }
        out.push(html);
        at += line.len();
    }
    out
}

fn spans(lang: Option<CodeLang>, text: &str) -> Vec<(Range<usize>, Highlight)> {
    lang.map(|l| l.spans(text)).unwrap_or_default()
}

/// The page's style: light colors, and dark ones for a reader that prefers them unless the
/// page is for paper.
fn style(paper: bool) -> String {
    let colors = |id: &str| {
        let t = themes::find(id).unwrap_or(themes::active());
        let mut s = format!(
            "--bg:#{:06x};--panel:#{:06x};--text:#{:06x};--dim:#{:06x};--line:#{:06x};--link:#{:06x};--err:#{:06x};",
            t.ui.editor_bg, t.ui.panel, t.ui.text, t.ui.text_muted, t.ui.divider, t.ui.accent, t.ui.error
        );
        for (i, k) in KINDS.iter().enumerate() {
            let _ = write!(s, "--s{i}:#{:06x};", syntax_color(&t.syntax, *k));
        }
        s
    };
    let mut css = format!(":root{{color-scheme:light;{}}}\n", colors("light"));
    if !paper {
        let _ = writeln!(css, "@media screen and (prefers-color-scheme:dark){{:root{{color-scheme:dark;{}}}}}", colors("dark"));
    }
    css.push_str(include_str!("html_page.css"));
    for i in 0..KINDS.len() {
        let _ = write!(css, ".s{i}{{color:var(--s{i})}}");
    }
    css
}

fn page(title: &str, body: &str, o: &Options) -> String {
    // The one script there may be is known by this word, which nothing in the body can guess.
    let word = notebook::new_id();
    let (policy, script) = match o.print {
        true => (format!("; script-src 'nonce-{word}'"), format!("<script nonce=\"{word}\">addEventListener('load',()=>print())</script>\n")),
        false => Default::default(),
    };
    format!(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; style-src 'unsafe-inline'{policy}\">\n<meta name=\"viewport\" content=\"width=device-width\">\n<title>{}</title>\n<style>\n{}\n</style>\n</head>\n<body>\n{body}{script}</body>\n</html>\n",
        escape(title),
        style(o.paper)
    )
}

/// A picture of the project as an address with the picture in it.
fn picture(src: &str, dir: &Path, root: &Path) -> Option<String> {
    if !crate::links::local_path(src) {
        return None;
    }
    let decoded = crate::markdown_view::percent_decode(src);
    if !crate::links::local_path(&decoded) {
        return None;
    }
    // Through links, too, only what is inside the project gets into a page to hand on.
    let path = std::fs::canonicalize(dir.join(decoded)).ok()?;
    let meta = std::fs::metadata(&path).ok()?;
    if !path.starts_with(std::fs::canonicalize(root).ok()?) || !meta.is_file() || meta.len() > MAX_PICTURE {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let svg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    // An SVG shown as a picture runs no scripts and loads nothing.
    let kind = if svg { "image/svg+xml" } else { picture_type(&bytes)? };
    Some(data_uri(kind, &bytes))
}

fn masked_text(text: &str) -> String {
    let pem = text.contains("PRIVATE KEY-----");
    text.split('\n').map(|l| crate::editor::masked(l, None, pem)).collect::<Vec<_>>().join("\n")
}

/// The notebook with the secrets of its cells and outputs as bullets. Colors of the code are
/// found after this: a bullet inside a string stays in it.
pub fn masked_notebook(mut nb: Notebook) -> Notebook {
    fn mask(v: &mut Value) {
        *v = Value::String(masked_text(&notebook::multiline(v)));
    }
    for cell in &mut nb.cells {
        cell.source = masked_text(&cell.source);
        for o in &mut cell.outputs {
            for key in ["text", "traceback", "evalue"] {
                if let Some(v) = o.get_mut(key) {
                    // The lines of a traceback have no ends of their own.
                    if let (true, Some(lines)) = (key == "traceback", v.as_array_mut()) {
                        lines.iter_mut().for_each(mask);
                    } else {
                        mask(v);
                    }
                }
            }
            for (kind, v) in o.get_mut("data").and_then(Value::as_object_mut).into_iter().flatten() {
                if kind.starts_with("text/") {
                    mask(v);
                }
            }
        }
    }
    nb
}

/// Makes the page. Reads pictures: not for the UI thread.
pub fn build(subject: Subject, o: &Options) -> String {
    match subject {
        Subject::Code { path, title, first, text, lang } => {
            let place = path.strip_prefix(&o.root).unwrap_or(&path).display().to_string().replace('\\', "/");
            let lines = colored(&text, &spans(lang, &text), Some(&path), o.hide_secrets);
            let mut body = String::with_capacity(text.len() * 3);
            let _ = writeln!(body, "<table class=\"code\">\n<thead><tr><th colspan=\"2\">{}</th></tr></thead>\n<tbody>", escape(&place));
            for (i, l) in lines.iter().enumerate() {
                let _ = writeln!(body, "<tr><td>{}</td><td>{l}</td></tr>", first + i);
            }
            body.push_str("</tbody>\n</table>\n");
            page(&title, &body, o)
        }
        Subject::Markdown { path, title, text } => {
            let text = if o.hide_secrets { masked_text(&text) } else { text };
            let dir = path.parent().unwrap_or(&o.root).to_path_buf();
            let doc = markdown::parse(&text);
            let body = Writer { code: &|l, t| fenced(l, t), picture: &|s| picture(s, &dir, &o.root) }.write(&doc);
            page(&title, &format!("<main>\n{body}</main>\n"), o)
        }
        Subject::Notebook { path, title, notebook } => {
            let nb = if o.hide_secrets { masked_notebook(*notebook) } else { *notebook };
            let dir = path.parent().unwrap_or(&o.root).to_path_buf();
            let body = notebook::export::Page { code: &|l, t| fenced(l, t), picture: &|s| picture(s, &dir, &o.root), unsupported: unsupported() }.body(&nb);
            page(&title, &format!("<main>\n{body}</main>\n"), o)
        }
    }
}

/// Said in place of an output that needs scripts.
pub fn unsupported() -> &'static str {
    i18n::tr("This output is interactive: it can be seen only in the notebook")
}

fn fenced(lang: &str, text: &str) -> String {
    colored(text, &spans(crate::markdown_view::fence_lang(lang), text), None, false).join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(root: &Path) -> Options {
        Options { root: root.into(), hide_secrets: true, paper: true, print: false }
    }

    fn code(name: &str, text: &str) -> Subject {
        Subject::Code { path: PathBuf::from("/p").join(name), title: name.into(), first: 1, text: text.into(), lang: CodeLang::of_path(Path::new(name)) }
    }

    #[test]
    fn code_is_escaped_numbered_and_colored() {
        let h = build(code("a.py", "def f():\r\n\treturn '<é&😀>'\r\n"), &options(Path::new("/p")));
        assert!(h.contains(">a.py</th>"), "{h}");
        assert!(h.contains(&format!("<tr><td>1</td><td><span class=\"s{}\">def</span>", class(Highlight::Keyword))), "{h}");
        assert!(h.contains("&lt;é&amp;😀&gt;"), "{h}");
        assert!(h.contains("<td>\t<span"), "{h}");
        // The style sheet has the line ends git gave its file, the code has none of its own.
        assert!(!h.split("</style>").nth(1).unwrap_or("\r").contains('\r'));
        assert!(!h.contains("prefers-color-scheme"));
        // An empty file is a page, too.
        assert!(build(code("a.txt", ""), &options(Path::new("/p"))).contains("</html>"));
    }

    #[test]
    fn numbers_start_where_the_selection_does() {
        let Subject::Code { path, title, text, lang, .. } = code("a.py", "x\ny") else { unreachable!() };
        let h = build(Subject::Code { path, title, text, lang, first: 41 }, &options(Path::new("/p")));
        assert!(h.contains("<td>41</td>") && h.contains("<td>42</td>") && !h.contains("<td>43</td>"));
    }

    #[test]
    fn secrets_are_hidden() {
        let secret = "ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8";
        let line = format!("TOKEN = \"{secret}\"\n");
        assert!(!build(code("a.py", &line), &options(Path::new("/p"))).contains(secret));
        let shown = Options { hide_secrets: false, ..options(Path::new("/p")) };
        assert!(build(code("a.py", &line), &shown).contains(secret));
        let nb = serde_json::json!({"nbformat": 4, "nbformat_minor": 5, "metadata": {}, "cells": [
            {"cell_type": "code", "metadata": {}, "execution_count": 1, "source": [line], "outputs": [
                {"output_type": "stream", "name": "stdout", "text": [line]},
                {"output_type": "display_data", "metadata": {}, "data": {"text/html": format!("<b>{line}</b>"), "text/plain": line}},
                {"output_type": "error", "ename": "E", "evalue": line, "traceback": [line]}
            ]},
            {"cell_type": "markdown", "metadata": {}, "source": line}
        ]});
        let nb = Notebook::parse(&nb.to_string()).unwrap();
        assert!(!serde_json::to_string(&masked_notebook(nb.clone()).to_text()).unwrap().contains(secret));
        let subject = Subject::Notebook { path: "/p/a.ipynb".into(), title: "a".into(), notebook: Box::new(nb) };
        assert!(!build(subject, &options(Path::new("/p"))).contains(secret));
    }

    #[test]
    fn a_page_runs_nothing_of_the_document() {
        let text = "# Hi\n<script>evil()</script>\n[x](javascript:evil()) ![p](http://e/x.png)\n";
        let subject = || Subject::Markdown { path: "/p/a.md".into(), title: "<a>".into(), text: text.into() };
        let h = build(subject(), &options(Path::new("/p")));
        assert!(!h.contains("<script") && !h.contains("href=\"javascript") && !h.contains("src=\"http"), "{h}");
        assert!(h.contains("<title>&lt;a&gt;</title>"));
        // The one script of a page to print has a word that differs every time.
        let print = Options { print: true, ..options(Path::new("/p")) };
        let (a, b) = (build(subject(), &print), build(subject(), &print));
        assert_eq!(a.matches("<script").count(), 1);
        assert_ne!(a, b);
    }

    #[test]
    fn pictures_come_from_the_project() {
        let dir = std::env::temp_dir().join(format!("litebrisk-page-{}", std::process::id()));
        let root = dir.join("prö ject");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        let png = b"\x89PNG\r\n\x1a\nxxxx";
        std::fs::write(root.join("a b.png"), png).unwrap();
        std::fs::write(root.join("text.png"), "secret").unwrap();
        std::fs::write(dir.join("out.png"), png).unwrap();
        let docs = root.join("docs");
        assert!(picture("../a%20b.png", &docs, &root).is_some_and(|p| p.starts_with("data:image/png;base64,")));
        for bad in ["../text.png", "../../out.png", "no.png", "http://e/x.png", "//e/x.png", "..", ""] {
            assert_eq!(picture(bad, &docs, &root), None, "{bad}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
