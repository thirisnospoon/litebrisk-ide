//! Completion in Django / Jinja2 templates (tags, filters, variables, block names) and of the
//! names Python code and templates share: templates, URL names, static files.

use crate::{ts, Framework, Index};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tree_sitter::Node;

/// What can be completed at a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    Template,
    Url,
    Static,
    Tag,
    Filter,
    Variable,
    /// A name after the dot of a variable.
    Attribute,
    /// The name after `{% block`.
    Block,
    /// A tag library after `{% load`.
    Library,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub detail: String,
}

/// How far before the caret a tag may start.
const REACH: usize = 4096;
/// Base templates followed upwards (`{% extends %}`).
const MAX_PARENTS: usize = 8;

const DJANGO_TAGS: &[&str] = &[
    "autoescape", "block", "comment", "csrf_token", "cycle", "debug", "extends", "filter", "firstof", "for", "if", "ifchanged", "include", "load", "lorem",
    "now", "partial", "partialdef", "querystring", "regroup", "resetcycle", "spaceless", "templatetag", "url", "verbatim", "widthratio", "with",
];
const DJANGO_FILTERS: &[&str] = &[
    "add", "addslashes", "capfirst", "center", "cut", "date", "default", "default_if_none", "dictsort", "dictsortreversed", "divisibleby", "escape",
    "escapejs", "escapeseq", "filesizeformat", "first", "floatformat", "force_escape", "get_digit", "iriencode", "join", "json_script", "last", "length",
    "linebreaks", "linebreaksbr", "linenumbers", "ljust", "lower", "make_list", "phone2numeric", "pluralize", "pprint", "random", "rjust", "safe", "safeseq",
    "slice", "slugify", "stringformat", "striptags", "time", "timesince", "timeuntil", "title", "truncatechars", "truncatechars_html", "truncatewords",
    "truncatewords_html", "unordered_list", "upper", "urlencode", "urlize", "urlizetrunc", "wordcount", "wordwrap", "yesno",
];
/// Django's own tag libraries: name, tags, filters.
const DJANGO_LIBRARIES: &[(&str, &[&str], &[&str])] = &[
    ("static", &["static", "get_static_prefix", "get_media_prefix"], &[]),
    (
        "i18n",
        &["translate", "blocktranslate", "trans", "blocktrans", "language", "get_current_language", "get_available_languages", "get_current_language_bidi", "get_language_info", "get_language_info_list"],
        &["language_name", "language_name_local", "language_name_translated", "language_bidi"],
    ),
    ("l10n", &["localize"], &["localize", "unlocalize"]),
    ("tz", &["localtime", "timezone", "get_current_timezone"], &["localtime", "timezone", "utc"]),
    ("cache", &["cache"], &[]),
    ("humanize", &[], &["apnumber", "intcomma", "intword", "naturalday", "naturaltime", "ordinal"]),
];
const JINJA_TAGS: &[&str] = &["autoescape", "block", "call", "extends", "filter", "for", "from", "if", "import", "include", "macro", "raw", "set", "with"];
const JINJA_FILTERS: &[&str] = &[
    "abs", "attr", "batch", "capitalize", "center", "count", "default", "dictsort", "escape", "filesizeformat", "first", "float", "forceescape", "format",
    "groupby", "indent", "int", "items", "join", "last", "length", "list", "lower", "map", "max", "min", "pprint", "random", "reject", "rejectattr", "replace",
    "reverse", "round", "safe", "select", "selectattr", "slice", "sort", "string", "striptags", "sum", "title", "tojson", "trim", "truncate", "unique", "upper",
    "urlencode", "urlize", "wordcount", "wordwrap", "xmlattr",
];
/// Tags closed by `end<tag>`. A custom Django tag with an end tag is recognized by it.
const PAIRED: &[&str] = &[
    "autoescape", "block", "blocktrans", "blocktranslate", "cache", "call", "comment", "filter", "for", "if", "ifchanged", "language", "localize", "localtime",
    "macro", "partialdef", "raw", "spaceless", "timezone", "verbatim", "with",
];

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The first word of a tag's body: `if` in `- if x`.
fn tag_name(body: &str) -> &str {
    let b = body.trim_start_matches(['-', '+']).trim_start();
    &b[..b.find(|c| !is_word(c)).unwrap_or(b.len())]
}

/// What follows the tag name.
fn tag_args(body: &str) -> &str {
    let b = body.trim_start_matches(['-', '+']).trim_start();
    b[tag_name(body).len()..].trim()
}

/// The tag or expression open at `offset`: whether it is `{% %}`, and its text up to there.
fn open_tag(src: &str, offset: usize) -> Option<(bool, usize)> {
    let mut from = offset.saturating_sub(REACH);
    while !src.is_char_boundary(from) {
        from += 1;
    }
    let before = src.get(from..offset)?;
    let open = [before.rfind("{%"), before.rfind("{{"), before.rfind("{#")].into_iter().flatten().max()?;
    let kind = &before[open..open + 2];
    let close = match kind {
        "{%" => "%}",
        "{{" => "}}",
        _ => return None,
    };
    (!before[open + 2..].contains(close)).then_some((kind == "{%", from + open + 2))
}

/// What is completed at a byte offset of a template and where the completed name starts.
/// The tag need not be closed yet.
pub fn template_spot(src: &str, offset: usize) -> Option<(Want, usize)> {
    let (is_tag, start) = open_tag(src, offset)?;
    let body = &src[start..offset];
    let tag = if is_tag { tag_name(body) } else { "" };
    // An open quote: its place in the body.
    let mut quote: Option<(char, usize)> = None;
    for (i, c) in body.char_indices() {
        match quote {
            Some((q, _)) if q == c => quote = None,
            None if c == '"' || c == '\'' => quote = Some((c, i)),
            _ => {}
        }
    }
    if let Some((_, q)) = quote {
        let before = body[..q].trim_end();
        let first = tag_args(&body[..q]).is_empty();
        let want = if before.ends_with("url_for(") {
            Want::Url
        } else if before.ends_with("filename=") {
            Want::Static
        } else {
            match tag {
                // Jinja's `{% include ['a.html', 'b.html'] %}`.
                "extends" | "include" | "import" | "from" if first || before.ends_with(['[', ',']) => Want::Template,
                "url" if first => Want::Url,
                "static" if first => Want::Static,
                _ => return None,
            }
        };
        return Some((want, start + q + 1));
    }
    let word = body.rfind(|c| !is_word(c)).map_or(0, |i| i + body[i..].chars().next().map_or(1, char::len_utf8));
    let before = &body[..word];
    if body[word..].starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let at = start + word;
    if is_tag && before.trim_start_matches(['-', '+']).trim().is_empty() {
        return Some((Want::Tag, at));
    }
    let prev = before.trim_end();
    if prev.ends_with('|') {
        return Some((Want::Filter, at));
    }
    if let Some(object) = prev.strip_suffix('.') {
        return object.ends_with(is_word).then_some((Want::Attribute, at));
    }
    let args = tag_args(before);
    match tag {
        "block" => return args.is_empty().then_some((Want::Block, at)),
        "load" => return Some((Want::Library, at)),
        // A name being declared.
        "for" if !args.split_whitespace().any(|w| w == "in") => return None,
        "set" if !args.contains('=') => return None,
        "macro" | "comment" | "csrf_token" | "raw" | "verbatim" | "spaceless" | "autoescape" | "else" | "empty" | "partialdef" | "partial" => return None,
        t if t.starts_with("end") => return None,
        _ => {}
    }
    // `{% url 'x' as |`.
    (prev.split_whitespace().next_back() != Some("as")).then_some((Want::Variable, at))
}

/// Words one of which stands shortly before every string `python_spot` completes: a cheap
/// test before the file is parsed.
const PYTHON_WORDS: &[&str] = &["render", "template", "Template", "reverse", "redirect", "resolve_url", "url_for", "static"];

/// What is completed at a byte offset of Python source: a string that names a template, a
/// URL or a static file.
pub fn python_spot(src: &str, offset: usize) -> Option<(Want, usize)> {
    let mut from = offset.saturating_sub(400);
    while !src.is_char_boundary(from) {
        from += 1;
    }
    let near = src.get(from..offset)?;
    if !near.contains(['"', '\'']) || !PYTHON_WORDS.iter().any(|w| near.contains(w)) {
        return None;
    }
    let tree = ts::parse(src)?;
    let mut n = tree.root_node().descendant_for_byte_range(offset, offset)?;
    // Between a string and what follows it the node after is found: look from the left too.
    if n.kind() != "string" && n.parent().is_none_or(|p| p.kind() != "string") {
        n = tree.root_node().descendant_for_byte_range(offset.checked_sub(1)?, offset)?;
    }
    while n.kind() != "string" {
        n = n.parent()?;
    }
    let text = ts::text(n, src);
    let q = text.find(['"', '\''])?;
    let quote = if text[q..].starts_with("\"\"\"") || text[q..].starts_with("'''") { 3 } else { 1 };
    let start = n.start_byte() + q + quote;
    if text[..q].contains(['f', 'F', 'b', 'B']) || offset < start || (offset >= n.end_byte() && text.len() > q + quote) {
        return None;
    }
    let parent = n.parent()?;
    let want = match parent.kind() {
        "argument_list" => {
            let call = parent.parent().filter(|c| c.kind() == "call")?;
            let (args, _) = ts::args(call);
            let i = args.iter().position(|a| a.id() == n.id())?;
            match (ts::call_name(call, src)?, i) {
                ("reverse" | "reverse_lazy" | "resolve_url" | "redirect" | "url_for", 0) => Want::Url,
                ("static", 0) => Want::Static,
                ("render", 1) | ("TemplateResponse", 0 | 1) | ("render_template" | "render_to_string" | "get_template", 0) => Want::Template,
                _ => return None,
            }
        }
        "keyword_argument" => match ts::text(parent.child_by_field_name("name")?, src) {
            "template_name" => Want::Template,
            "name" if parent.parent().and_then(|l| l.parent()).and_then(|c| ts::call_name(c, src)) == Some("TemplateResponse") => Want::Template,
            "filename" => {
                let call = parent.parent()?.parent()?;
                let first = ts::args(call).0.first().and_then(|a| ts::string_value(*a, src));
                if ts::call_name(call, src) != Some("url_for") || first.as_deref() != Some("static") {
                    return None;
                }
                Want::Static
            }
            _ => return None,
        },
        "assignment" if parent.child_by_field_name("left").is_some_and(|l| ts::text(l, src) == "template_name") => Want::Template,
        _ => return None,
    };
    Some((want, start))
}

/// The tags of `src`: name and arguments of each `{% %}`, in order. Inside `verbatim`, `raw`
/// and `comment` only the end tag counts.
fn tags(src: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut skip: Option<&str> = None;
    let mut i = 0;
    while let Some(open) = src[i..].find("{%").map(|p| i + p + 2) {
        let Some(len) = src[open..].find("%}") else { break };
        let body = &src[open..open + len];
        i = open + len + 2;
        let name = tag_name(body);
        if let Some(t) = skip {
            if name.strip_prefix("end") != Some(t) {
                continue;
            }
            skip = None;
        } else if matches!(name, "verbatim" | "raw" | "comment") {
            skip = Some(name);
        }
        out.push((name, tag_args(body).trim_end_matches(['-', '+']).trim_end()));
    }
    out
}

/// The tags still open at the end of `src`, outermost first.
fn open_blocks(src: &str) -> Vec<(&str, &str)> {
    let mut open: Vec<(&str, &str)> = Vec::new();
    for (name, args) in tags(src) {
        if let Some(end) = name.strip_prefix("end") {
            if let Some(i) = open.iter().rposition(|(n, _)| *n == end) {
                open.truncate(i);
            }
        } else if PAIRED.contains(&name) {
            open.push((name, args));
        }
    }
    open
}

/// Names a template gives itself before `src` ends: loop variables and `with` names of the
/// open blocks, `{% set %}` and `… as name`.
fn local_names(src: &str, django: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |s: &str| {
        let s = s.trim();
        if !s.is_empty() && s.chars().all(is_word) && !out.iter().any(|o| o == s) {
            out.push(s.to_string());
        }
    };
    for (name, args) in open_blocks(src).into_iter().rev() {
        match name {
            "for" => {
                if let Some((vars, _)) = args.split_once(" in ") {
                    vars.split(',').for_each(&mut add);
                }
                add(if django { "forloop" } else { "loop" });
            }
            "with" => {
                for (i, _) in args.match_indices('=') {
                    add(args[..i].rsplit(|c: char| !is_word(c)).next().unwrap_or(""));
                }
                if let Some((_, n)) = args.rsplit_once(" as ") {
                    add(n);
                }
            }
            "macro" => {
                if let Some((_, params)) = args.split_once('(') {
                    params.trim_end_matches(')').split(',').for_each(|p| add(p.split('=').next().unwrap_or("")));
                }
            }
            _ => {}
        }
    }
    for (name, args) in tags(src) {
        match name {
            "set" => args.split('=').next().unwrap_or("").split(',').for_each(&mut add),
            "for" | "with" | "import" | "from" | "macro" => {}
            _ => {
                if let Some((_, n)) = args.rsplit_once(" as ") {
                    add(n);
                }
            }
        }
    }
    out
}

/// Where a loop or a `with` around the end of `src` takes `name` from: the expression, the
/// byte of its tag, and whether the name is one of several (a loop's).
pub(crate) fn given_in_template<'a>(src: &'a str, name: &str) -> Option<((&'a str, usize), bool)> {
    let tag_of = |part: &str| (part.as_ptr() as usize).saturating_sub(src.as_ptr() as usize);
    open_blocks(src).into_iter().rev().find_map(|(tag, args)| match tag {
        "for" => {
            let (vars, of) = args.split_once(" in ")?;
            let of = of.split_whitespace().next()?;
            (vars.trim() == name).then_some(((of, tag_of(args)), true))
        }
        "with" => {
            let given = args.split_whitespace().find_map(|w| w.strip_prefix(name)?.strip_prefix('='));
            let of = given.or_else(|| args.split_once(" as ").filter(|(_, n)| n.trim() == name).map(|(of, _)| of.trim()))?;
            Some(((of, tag_of(args)), false))
        }
        _ => None,
    })
}

/// The chain of names that ends at byte `at`: `post.author` in `{{ post.author`.
pub(crate) fn chain_before(src: &str, at: usize) -> &str {
    let before = &src[..at];
    &before[before.rfind(|c| !is_word(c) && c != '.').map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8))..]
}

/// The function or class around a node.
fn scope_of<'t>(n: Node<'t>, kind: &str) -> Option<Node<'t>> {
    std::iter::successors(n.parent(), |p| p.parent()).find(|p| p.kind() == kind)
}

fn dict_keys(n: Node, src: &str, out: &mut Vec<String>) {
    let mut c = n.walk();
    if n.kind() == "dictionary" {
        out.extend(n.named_children(&mut c).filter(|p| p.kind() == "pair").filter_map(|p| p.child_by_field_name("key")).filter_map(|k| ts::string_value(k, src)));
    } else if n.kind() == "call" && ts::call_name(n, src) == Some("dict") {
        out.extend(ts::args(n).1.iter().map(|(k, _)| ts::text(*k, src).to_string()));
    }
}

/// Keys put into the dict `name` anywhere in `scope`: `name = {...}`, `name["k"] = …`,
/// `name.update(...)`.
fn dict_built(scope: Node, name: &str, src: &str, out: &mut Vec<String>) {
    ts::walk(scope, &mut |n| match n.kind() {
        "assignment" => {
            let (Some(l), Some(r)) = (n.child_by_field_name("left"), n.child_by_field_name("right")) else { return };
            if ts::text(l, src) == name {
                dict_keys(r, src, out);
            } else if l.kind() == "subscript" && l.child_by_field_name("value").is_some_and(|v| ts::text(v, src) == name) {
                out.extend(l.child_by_field_name("subscript").and_then(|k| ts::string_value(k, src)));
            }
        }
        "call" => {
            let on = n.child_by_field_name("function").map(|f| ts::text(f, src));
            if on.and_then(|f| f.strip_suffix(".update")) == Some(name) {
                let (args, kw) = ts::args(n);
                args.iter().for_each(|a| dict_keys(*a, src, out));
                out.extend(kw.iter().map(|(k, _)| ts::text(*k, src).to_string()));
            }
        }
        _ => {}
    });
}

/// Variables the Python source `src` passes to the template `name`.
fn context_names(src: &str, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(tree) = ts::parse(src) else { return out };
    ts::walk(tree.root_node(), &mut |n| {
        if ts::string_value(n, src).as_deref() != Some(name) {
            return;
        }
        // The value itself, or the value of `template_name=` / `name=`.
        let arg = n.parent().filter(|p| p.kind() == "keyword_argument").unwrap_or(n);
        if let Some(call) = arg.parent().filter(|p| p.kind() == "argument_list").and_then(|l| l.parent()).filter(|c| c.kind() == "call") {
            let (args, kw) = ts::args(call);
            let mut context = |v: Node| {
                if v.kind() == "identifier" {
                    if let Some(f) = scope_of(call, "function_definition") {
                        dict_built(f, ts::text(v, src), src, &mut out);
                    }
                } else {
                    dict_keys(v, src, &mut out);
                }
            };
            args.iter().filter(|a| a.id() != n.id()).for_each(|a| context(*a));
            for (k, v) in &kw {
                match ts::text(*k, src) {
                    "context" | "extra_context" => context(*v),
                    _ => {}
                }
            }
            // Flask: every keyword is a variable.
            if ts::call_name(call, src) == Some("render_template") {
                out.extend(kw.iter().map(|(k, _)| ts::text(*k, src).to_string()));
            }
        } else if n.parent().is_some_and(|p| p.kind() == "assignment") {
            // `template_name = "…"` of a class-based view.
            let Some(class) = scope_of(n, "class_definition") else { return };
            class_context(class, src, &mut out);
        }
    });
    out
}

/// Variables of a class-based view: what its base class gives, `context_object_name`,
/// `extra_context` and what `get_context_data` adds.
fn class_context(class: Node, src: &str, out: &mut Vec<String>) {
    out.push("view".into());
    let bases = class.child_by_field_name("superclasses").map_or("", |b| ts::text(b, src));
    if bases.contains("ListView") || bases.contains("ArchiveView") {
        out.extend(["object_list", "page_obj", "paginator", "is_paginated"].map(String::from));
    }
    if ["DetailView", "UpdateView", "DeleteView"].iter().any(|v| bases.contains(v)) {
        out.push("object".into());
    }
    if ["FormView", "CreateView", "UpdateView", "DeleteView", "LoginView"].iter().any(|v| bases.contains(v)) {
        out.push("form".into());
    }
    ts::walk(class, &mut |n| match n.kind() {
        "assignment" => {
            let (Some(l), Some(r)) = (n.child_by_field_name("left"), n.child_by_field_name("right")) else { return };
            match ts::text(l, src) {
                "context_object_name" => out.extend(ts::string_value(r, src)),
                "extra_context" => dict_keys(r, src, out),
                _ => {}
            }
        }
        "function_definition" if n.child_by_field_name("name").is_some_and(|f| ts::text(f, src) == "get_context_data") => {
            // The dict it returns, and `super().get_context_data(key=…)`.
            let mut returned = Vec::new();
            ts::walk(n, &mut |c| match c.kind() {
                "return_statement" => returned.extend(c.named_child(0)),
                "call" if ts::call_name(c, src) == Some("get_context_data") => {
                    out.extend(ts::args(c).1.iter().map(|(k, _)| ts::text(*k, src).to_string()));
                }
                _ => {}
            });
            for r in returned {
                if r.kind() == "identifier" {
                    dict_built(n, ts::text(r, src), src, out);
                } else {
                    dict_keys(r, src, out);
                }
            }
        }
        _ => {}
    });
}

/// Tags and filters a `templatetags` module registers with a decorator.
fn registered(src: &str) -> (Vec<String>, Vec<String>) {
    let (mut tags, mut filters) = (Vec::new(), Vec::new());
    let Some(tree) = ts::parse(src) else { return (tags, filters) };
    ts::walk(tree.root_node(), &mut |n| {
        if n.kind() != "decorated_definition" {
            return;
        }
        let Some(func) = n.child_by_field_name("definition").and_then(|d| d.child_by_field_name("name")) else { return };
        let mut c = n.walk();
        for d in n.named_children(&mut c).filter(|d| d.kind() == "decorator") {
            let Some(e) = d.named_child(0) else { continue };
            let (target, name) = if e.kind() == "call" {
                let (args, kw) = ts::args(e);
                // `@register.filter("cut")`, `@register.simple_tag(name="now")`; the first
                // argument of `inclusion_tag` is its template.
                let named = ts::kwarg(&kw, "name", src).or(args.first().copied()).and_then(|v| ts::string_value(v, src));
                (e.child_by_field_name("function").map_or("", |f| ts::text(f, src)), named)
            } else {
                (ts::text(e, src), None)
            };
            let func = || ts::text(func, src).to_string();
            match target.rsplit('.').next().unwrap_or("") {
                "filter" => filters.push(name.unwrap_or_else(func)),
                "tag" | "simple_tag" | "simple_block_tag" => tags.push(name.unwrap_or_else(func)),
                "inclusion_tag" => tags.push(name.filter(|n| !crate::looks_like_template(n)).unwrap_or_else(func)),
                _ => {}
            }
        }
    });
    (tags, filters)
}

fn rel_names<'a>(dirs: &'a [PathBuf], files: &'a [PathBuf]) -> impl Iterator<Item = (String, &'a Path)> {
    files.iter().flat_map(move |f| dirs.iter().filter_map(move |d| f.strip_prefix(d).ok()).map(move |r| (r.to_string_lossy().replace('\\', "/"), f.as_path())))
}

impl Index {
    /// Whether a template is Django's (else Jinja2's).
    fn is_django(&self, file: &Path) -> bool {
        if file.extension().is_some_and(|e| matches!(e.to_str(), Some("jinja" | "jinja2" | "j2"))) {
            return false;
        }
        self.routes.iter().any(|r| r.framework == Framework::Django) || self.py_files.iter().any(|p| p.file_name().is_some_and(|n| n == "manage.py"))
    }

    fn shown(&self, p: &Path) -> String {
        p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().replace('\\', "/")
    }

    /// What fits at `offset` of `src`, the text of `file` in the editor. Reads files of the
    /// project: not for the UI thread.
    pub fn complete(&self, file: &Path, src: &str, offset: usize, want: Want) -> Vec<Item> {
        let before = src.get(..offset).unwrap_or("");
        let django = self.is_django(file);
        // Label -> detail; the first of a name wins.
        let mut found: Vec<Item> = Vec::new();
        let mut add = |label: &str, detail: &str| {
            if !label.is_empty() && !found.iter().any(|i| i.label == label) {
                found.push(Item { label: label.to_string(), detail: detail.to_string() });
            }
        };
        match want {
            Want::Template => {
                let names: BTreeMap<String, &Path> = rel_names(&self.template_dirs, &self.template_files).filter(|(_, p)| *p != file).collect();
                names.iter().for_each(|(n, p)| add(n, &self.shown(p)));
            }
            Want::Static => {
                let names: BTreeMap<String, &Path> = rel_names(&self.static_dirs, &self.static_files).collect();
                names.iter().for_each(|(n, p)| add(n, &self.shown(p)));
            }
            Want::Url => {
                let mut names: Vec<(&str, &str)> = self.routes.iter().filter_map(|r| Some((r.name.as_deref()?, r.path.as_str()))).collect();
                names.sort();
                names.iter().for_each(|(n, p)| add(n, p));
            }
            Want::Tag => {
                // The tag inside which the caret is: its middle and end tags come first.
                let open = open_blocks(before.rfind("{%").map_or("", |i| &before[..i]));
                if let Some((name, _)) = open.last() {
                    match *name {
                        "if" => ["elif", "else"].iter().for_each(|t| add(t, "")),
                        "for" => add(if django { "empty" } else { "else" }, ""),
                        "ifchanged" => add("else", ""),
                        "blocktranslate" | "blocktrans" => add("plural", ""),
                        _ => {}
                    }
                    add(&format!("end{name}"), "");
                }
                if django {
                    self.libraries().into_iter().for_each(|l| {
                        if l.project || l.loaded(src) {
                            l.tags.iter().for_each(|t| add(t, &l.name));
                        }
                    });
                    DJANGO_TAGS.iter().for_each(|t| add(t, ""));
                } else {
                    JINJA_TAGS.iter().for_each(|t| add(t, ""));
                }
            }
            Want::Filter => {
                if django {
                    self.libraries().into_iter().for_each(|l| {
                        if l.project || l.loaded(src) {
                            l.filters.iter().for_each(|t| add(t, &l.name));
                        }
                    });
                }
                (if django { DJANGO_FILTERS } else { JINJA_FILTERS }).iter().for_each(|f| add(f, ""));
            }
            Want::Library => self.libraries().iter().for_each(|l| add(&l.name, if l.project { "templatetags" } else { "" })),
            Want::Block => {
                let own: Vec<&str> = tags(src).into_iter().filter(|(t, _)| *t == "block").map(|(_, a)| a).collect();
                for (path, text) in self.parents(src) {
                    let from = self.shown(&path);
                    for (_, name) in tags(&text).into_iter().filter(|(t, _)| *t == "block") {
                        let name = name.split_whitespace().next().unwrap_or("");
                        if !own.contains(&name) {
                            add(name, &from);
                        }
                    }
                }
            }
            Want::Attribute => {
                let chain = chain_before(src, offset);
                let tag = [before.rfind("{%"), before.rfind("{{")].into_iter().flatten().max().unwrap_or(0);
                let of = chain.rsplit_once('.').map_or("", |(of, _)| of);
                self.template_names_on(file, src, tag, of).iter().for_each(|i| add(&i.label, &i.detail));
            }
            Want::Variable => {
                let at = [before.rfind("{%"), before.rfind("{{")].into_iter().flatten().max().unwrap_or(0);
                local_names(&before[..at], django).iter().for_each(|n| add(n, ""));
                let names = self.template_names(file);
                for py in &self.py_files {
                    let Ok(text) = std::fs::read_to_string(py) else { continue };
                    for name in names.iter().filter(|n| text.contains(n.as_str())) {
                        let from = self.shown(py);
                        context_names(&text, name).iter().for_each(|v| add(v, &from));
                    }
                }
                let flask = self.routes.iter().any(|r| r.framework == Framework::Flask);
                let globals: &[&str] = match (django, flask) {
                    (true, _) => &["request", "user", "perms", "messages"],
                    (false, true) => &["request", "session", "g", "config", "url_for", "get_flashed_messages"],
                    (false, false) => &["request", "url_for"],
                };
                globals.iter().for_each(|g| add(g, ""));
            }
        }
        found
    }

    /// The templates `src` extends, nearest first.
    fn parents(&self, src: &str) -> Vec<(PathBuf, String)> {
        let mut out: Vec<(PathBuf, String)> = Vec::new();
        let mut name = extends(src);
        while let Some(n) = name.take().filter(|_| out.len() < MAX_PARENTS) {
            let Some(path) = self.template_dirs.iter().map(|d| d.join(&n)).find(|p| p.is_file()) else { break };
            if out.iter().any(|(p, _)| *p == path) {
                break;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { break };
            name = extends(&text);
            out.push((path, text));
        }
        out
    }

    /// Django's tag libraries and the project's own (`templatetags/*.py`).
    fn libraries(&self) -> Vec<Library> {
        let own = self.py_files.iter().filter(|p| p.parent().and_then(|d| d.file_name()).is_some_and(|d| d == "templatetags")).filter_map(|p| {
            let name = p.file_stem()?.to_str().filter(|n| *n != "__init__")?.to_string();
            let (tags, filters) = registered(&std::fs::read_to_string(p).ok()?);
            Some(Library { name, project: true, tags, filters })
        });
        let strings = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
        let django = DJANGO_LIBRARIES.iter().map(|(n, t, f)| Library { name: n.to_string(), project: false, tags: strings(t), filters: strings(f) });
        own.chain(django).collect()
    }
}

struct Library {
    name: String,
    /// The project's own: offered before it is loaded, its name shown next to the tag.
    project: bool,
    tags: Vec<String>,
    filters: Vec<String>,
}

impl Library {
    fn loaded(&self, src: &str) -> bool {
        tags(src).iter().any(|(t, args)| *t == "load" && args.split_whitespace().any(|w| w == self.name))
    }
}

/// The template named by `{% extends "…" %}`.
fn extends(src: &str) -> Option<String> {
    let (_, args) = tags(src).into_iter().find(|(t, _)| *t == "extends")?;
    let q = args.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    args[1..].split(q).next().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The spot at `|` in `s`: what is wanted and the text already typed.
    fn t(s: &str) -> Option<(Want, String)> {
        let at = s.find('¦').unwrap();
        let src = s.replace('¦', "");
        template_spot(&src, at).map(|(w, start)| (w, src[start..at].to_string()))
    }

    fn py(s: &str) -> Option<(Want, String)> {
        let at = s.find('¦').unwrap();
        let src = s.replace('¦', "");
        python_spot(&src, at).map(|(w, start)| (w, src[start..at].to_string()))
    }

    fn some(w: Want, s: &str) -> Option<(Want, String)> {
        Some((w, s.to_string()))
    }

    #[test]
    fn template_spots() {
        assert_eq!(t("<p>{% ¦"), some(Want::Tag, ""));
        assert_eq!(t("<p>{%- inc¦ %}"), some(Want::Tag, "inc"));
        assert_eq!(t("{% include 'polls/de¦' %}"), some(Want::Template, "polls/de"));
        assert_eq!(t("{% include ['a.html', 'b¦'] %}"), some(Want::Template, "b"));
        assert_eq!(t("{% include 'a.html' with x='b¦' %}"), None);
        assert_eq!(t("<a href=\"{% url 'polls:¦' %}\">"), some(Want::Url, "polls:"));
        assert_eq!(t("{% url 'polls:detail' '¦' %}"), None);
        assert_eq!(t("{% static 'css/¦"), some(Want::Static, "css/"));
        assert_eq!(t("{{ url_for('¦') }}"), some(Want::Url, ""));
        assert_eq!(t("{{ url_for('static', filename='¦') }}"), some(Want::Static, ""));
        assert_eq!(t("{{ q.date|da¦ }}"), some(Want::Filter, "da"));
        assert_eq!(t("{{ ques¦ }}"), some(Want::Variable, "ques"));
        assert_eq!(t("{{ question.te¦ }}"), some(Want::Attribute, "te"));
        assert_eq!(t("{{ f().te¦ }}"), None);
        assert_eq!(t("{% if us¦ %}"), some(Want::Variable, "us"));
        assert_eq!(t("{% for q¦ in x %}"), None);
        assert_eq!(t("{% for q in x¦ %}"), some(Want::Variable, "x"));
        assert_eq!(t("{% block c¦ %}"), some(Want::Block, "c"));
        assert_eq!(t("{% load st¦ %}"), some(Want::Library, "st"));
        assert_eq!(t("{% url 'x' as na¦ %}"), None);
        assert_eq!(t("{# {% ¦ #}"), some(Want::Tag, ""));
        assert_eq!(t("{# na¦ #}"), None);
        assert_eq!(t("{% if x %} wo¦rd"), None);
        assert_eq!(t("{{ x|add:1¦ }}"), None);
    }

    #[test]
    fn python_spots() {
        assert_eq!(py("def f(request):\n    return render(request, \"¦\")\n"), some(Want::Template, ""));
        assert_eq!(py("def f(request):\n    return render(request, 'polls/i¦')\n"), some(Want::Template, "polls/i"));
        assert_eq!(py("render(\"¦\", 1)\n"), None);
        assert_eq!(py("class V:\n    template_name = \"po¦\"\n"), some(Want::Template, "po"));
        assert_eq!(py("x = reverse('polls:¦')\n"), some(Want::Url, "polls:"));
        assert_eq!(py("x = reverse('polls:detail', '¦')\n"), None);
        assert_eq!(py("url_for('static', filename='¦')\n"), some(Want::Static, ""));
        assert_eq!(py("render(request, f'polls/¦')\n"), None);
        assert_eq!(py("render(request, 'a.html')¦\n"), None);
        assert_eq!(py("# render template\nx = '¦'\n"), None);
    }

    #[test]
    fn blocks_and_local_names() {
        let s = "{% if a %}{% for k, v in d.items %}{% with n=v.x m=1 %}";
        assert_eq!(open_blocks(s).iter().map(|b| b.0).collect::<Vec<_>>(), ["if", "for", "with"]);
        assert_eq!(local_names(s, true), ["n", "m", "k", "v", "forloop"]);
        assert_eq!(local_names(&format!("{s}{{% endwith %}}{{% endfor %}}{{% url 'x' as link %}}"), true), ["link"]);
        assert_eq!(local_names("{% set total = 1 %}{% macro row(a, b=2) -%}", false), ["a", "b", "total"]);
        assert!(open_blocks("{% verbatim %}{% if x %}{% endverbatim %}").is_empty());
    }

    #[test]
    fn context_of_views() {
        let src = r#"
def index(request):
    context = {"latest": 1}
    context["more"] = 2
    context.update(extra=3)
    return render(request, "i.html", context)

def other(request):
    context = {"not_here": 1}
    return render(request, "i.html", {"inline": 1})

class L(generic.ListView):
    template_name = "i.html"
    context_object_name = "questions"

    def get_context_data(self, **kwargs):
        data = super().get_context_data(title="x", **kwargs)
        data["now"] = 1
        return data

def flask():
    return render_template("i.html", items=[])
"#;
        assert_eq!(
            context_names(src, "i.html"),
            ["latest", "more", "extra", "inline", "view", "object_list", "page_obj", "paginator", "is_paginated", "questions", "title", "now", "items"]
        );
        assert!(context_names(src, "none.html").is_empty());
    }

    #[test]
    fn registered_tags() {
        let src = "@register.filter\ndef cut_it(v): ...\n\n@register.filter(name=\"short\")\ndef f(v): ...\n\n@register.simple_tag(takes_context=True)\ndef now_is(c): ...\n\n@register.inclusion_tag(\"x.html\")\ndef box(): ...\n\n@other\ndef no(): ...\n";
        assert_eq!(registered(src), (vec!["now_is".to_string(), "box".into()], vec!["cut_it".to_string(), "short".into()]));
    }
}
