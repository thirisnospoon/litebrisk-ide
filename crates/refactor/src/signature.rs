//! Change Signature over a project: the function with its overrides and overloads, their
//! bodies and documentation, and the calls. What cannot be changed safely is left as it is
//! and reported.

use crate::calls::{node_at, CallSite, FuncId, Group};
use crate::project::{Module, Project};
use crate::rename::{apply, Change};
use crate::target::own_parameters;
use crate::uses::{in_libraries, Finder, Role, Why};
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;
use syntax::signature::{self as sig, NewSignature, Param, ParamKind};

/// Decorators after which a function still takes the parameters it is written with.
const PLAIN: &[&str] = &[
    "staticmethod", "classmethod", "abstractmethod", "override", "overload", "final", "cache", "lru_cache", "contextmanager", "asynccontextmanager", "deprecated", "wraps", "fixture",
    "no_type_check", "singledispatchmethod",
];

/// A place that was not changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Left {
    pub path: PathBuf,
    pub at: Range<usize>,
    /// The line, from 0.
    pub line: usize,
    pub why: String,
}

#[derive(Clone, Debug, Default)]
pub struct SignatureChange {
    pub changes: Vec<Change>,
    /// How many functions got the new parameters.
    pub functions: usize,
    pub calls: usize,
    pub left: Vec<Left>,
}

/// The parameters of another function of the group after the same change that takes `old` to
/// `new`: what it has of its own stays.
pub fn same_change(own: &[Param], old: &[Param], new: &NewSignature) -> Result<(String, Vec<(String, String)>), String> {
    let plain = |l: &[Param]| l.iter().filter(|p| p.kind == ParamKind::Plain).map(|p| p.name.clone()).collect::<Vec<_>>();
    let (old_plain, own_plain) = (plain(old), plain(own));
    // A parameter by its old name: the one of that name, else the one in the same place that
    // has a name of its own.
    let counterpart = |name: &str| -> Option<&Param> {
        own.iter().find(|p| p.name == name && p.kind != ParamKind::Separator).or_else(|| {
            let i = old_plain.iter().position(|n| n == name)?;
            let other = own_plain.get(i).filter(|n| !old.iter().any(|p| p.name == **n))?;
            own.iter().find(|p| p.name == *other)
        })
    };
    let was = |p: &Param| new.renames.iter().find(|(_, n)| *n == p.name).map_or(p.name.clone(), |r| r.0.clone());
    let mut renames = Vec::new();
    let mut out: Vec<(String, String)> = Vec::new();
    for p in &new.params {
        if p.kind == ParamKind::Separator {
            out.push((p.name.clone(), p.text.clone()));
            continue;
        }
        let before = was(p);
        match (old.iter().find(|o| o.name == before), counterpart(&before)) {
            (Some(o), Some(mine)) => {
                let text = if mine.text == o.text {
                    p.text.clone()
                } else if mine.name == before && before != p.name {
                    let stars = mine.text.len() - mine.text.trim_start_matches('*').len();
                    format!("{}{}{}", &mine.text[..stars], p.name, &mine.text[stars + mine.name.len()..])
                } else {
                    mine.text.clone()
                };
                if mine.name == before && before != p.name {
                    renames.push((before, p.name.clone()));
                }
                out.push((mine.name.clone(), text));
            }
            // It does without: `**kwargs` or another set of parameters.
            (Some(_), None) => {}
            (None, _) if own.iter().any(|m| m.name == p.name) => {}
            (None, _) => out.push((String::new(), p.text.clone())),
        }
    }
    // Its own parameters, each behind the one it followed.
    let shared: Vec<String> = old.iter().filter_map(|o| counterpart(&o.name)).map(|p| p.name.clone()).collect();
    let mut behind: Option<String> = None;
    for p in own {
        let known = shared.contains(&p.name) || p.kind == ParamKind::Separator;
        if !known && !out.iter().any(|o| o.0 == p.name) {
            let at = behind.as_ref().and_then(|b| out.iter().position(|o| o.0 == *b)).map_or(0, |i| i + 1);
            // Behind the ones just added there: calls through the base give those by position.
            let at = at + out[at..].iter().take_while(|o| o.0.is_empty()).count();
            out.insert(at, (p.name.clone(), p.text.clone()));
        }
        if p.kind != ParamKind::Separator {
            behind = Some(p.name.clone());
        }
    }
    // Its own separators, when the changed list has none.
    for (i, p) in own.iter().enumerate().filter(|(_, p)| p.kind == ParamKind::Separator) {
        if new.params.iter().any(|n| n.name == p.name && n.kind == p.kind) || old.iter().any(|o| o.name == p.name && o.kind == p.kind) {
            continue;
        }
        let next = own.get(i + 1).and_then(|n| out.iter().position(|o| o.0 == n.name));
        let previous = i.checked_sub(1).and_then(|i| out.iter().position(|o| o.0 == own[i].name)).map(|i| i + 1);
        if let Some(at) = if p.name == "*" { next.or(previous) } else { previous.or(next) } {
            out.insert(at, (p.name.clone(), p.text.clone()));
        }
    }
    let text = out.into_iter().map(|o| o.1).collect::<Vec<_>>().join(", ");
    check(&text)?;
    Ok((text, renames))
}

/// What Python itself refuses in a parameter list that parses.
pub fn check(list: &str) -> Result<(), String> {
    let params = sig::parse_params(list)?;
    let mut default = false;
    let (mut star, mut last) = (false, false);
    for p in &params {
        if last {
            return Err("nothing can follow **kwargs".into());
        }
        match p.kind {
            ParamKind::Plain if default && !p.default => return Err(format!("'{}' without a default follows one with a default", p.name)),
            ParamKind::Plain => default = p.default,
            ParamKind::Star if star => return Err("more than one '*'".into()),
            ParamKind::Star => star = true,
            ParamKind::Separator if p.name == "*" => {
                if star {
                    return Err("more than one '*'".into());
                }
                star = true;
            }
            ParamKind::DoubleStar => last = true,
            _ => {}
        }
    }
    let bare = params.iter().position(|p| p.kind == ParamKind::Separator && p.name == "*");
    if bare.is_some_and(|i| params.get(i + 1).is_none_or(|p| p.kind != ParamKind::KeywordOnly)) {
        return Err("a parameter must follow '*'".into());
    }
    Ok(())
}

/// Parameters of one function before and after.
struct Shape {
    old: Vec<Param>,
    new: Vec<Param>,
    renames: Vec<(String, String)>,
}

impl Finder<'_> {
    /// The functions that change with the one at `f`; the second list names what is
    /// overridden, for the question.
    pub fn signature_group(&self, f: FuncId, whole: bool) -> Option<(Group, Vec<String>)> {
        let own = self.project.module(f.file).and_then(|m| Some(own_parameters(m.src(m.leaf(f.at)?))))?;
        let mut g = self.group(f, whole && !own)?;
        let related = match &g.family {
            Some(_) if own => {
                let class = self.project.module(f.file).and_then(|m| m.class_around_at(f.at));
                let family = g.family.as_mut()?;
                family.defs.retain(|c| Some(*c) == class);
                let defs = family.defs.clone();
                family.all.retain(|k| self.project.provider(*k, &g.name).is_some_and(|d| defs.contains(&d)));
                g.defs.retain(|d| *d == f);
                Vec::new()
            }
            Some(family) => family.related.iter().map(|c| format!("{}.{}", self.project.class_name(*c), g.name)).collect(),
            None => Vec::new(),
        };
        Some((g, related))
    }

    /// `by_hand`: the user edited the list already, and may have changed the body as well.
    pub async fn change_signature(&self, f: FuncId, g: &Group, new: &NewSignature, by_hand: bool) -> Result<SignatureChange, String> {
        check(&new.text)?;
        let p = self.project;
        let m = p.module(f.file).ok_or("the file cannot be read")?;
        let old = m.params(f.at);
        let mut out = SignatureChange::default();
        let mut edits: BTreeMap<usize, Vec<(Range<usize>, String)>> = BTreeMap::new();
        let mut shapes: Vec<Shape> = vec![Shape { old: sig::renamed(&old, &new.renames), new: new.params.clone(), renames: new.renames.clone() }];
        let mut documented: Vec<(FuncId, Vec<String>)> = Vec::new();
        for d in &g.defs {
            let Some(m) = p.module(d.file) else { continue };
            let Some(def) = sig::definition_at(&m.tree, &m.text, d.at) else { continue };
            let Some(range) = def.params_range.clone() else { continue };
            let changed = if *d == f { Ok((new.text.clone(), new.renames.clone())) } else { same_change(&def.params, &old, new) };
            let changed = changed.and_then(|c| {
                let body = sig::rename_in_body(&m.tree, &m.text, d.at, &c.1);
                let body = if by_hand && *d == f { body.unwrap_or_default() } else { body? };
                Ok((body, sig::parse_params(&c.0)?, c))
            });
            match changed {
                Ok((body, params, (text, renames))) => {
                    let e = edits.entry(d.file).or_default();
                    e.extend(body);
                    for (o, n) in &renames {
                        e.extend(syntax::documented_param(&m.tree, &m.text, d.at, o).into_iter().map(|r| (r, n.clone())));
                    }
                    let same = |a: &str, b: &str| a.split_whitespace().eq(b.split_whitespace());
                    if !same(m.src_range(&range), &text) {
                        e.push((range, text));
                    }
                    let dropped = def.params.iter().filter(|q| !params.iter().any(|n| n.name == q.name) && !renames.iter().any(|r| r.0 == q.name));
                    documented.push((*d, dropped.map(|q| q.name.clone()).collect()));
                    for q in documented.last().iter().flat_map(|d| &d.1) {
                        if let Some(u) = m.param_range(d.at, q).and_then(|r| crate::calls::in_function(&m, d.at, &r, q).into_iter().find(|u| u.role == Role::Use)) {
                            out.left.push(left(&m, p, u.range, format!("still uses '{q}'")));
                        }
                    }
                    if *d != f {
                        shapes.push(Shape { old: sig::renamed(&def.params, &renames), new: params, renames });
                    }
                    out.functions += 1;
                    let changes_calls = m.func_node(d.at).map(|n| m.decorators(n)).unwrap_or_default();
                    if let Some(name) = changes_calls.iter().find(|n| !PLAIN.contains(&n.rsplit('.').next().unwrap_or(n)) && !n.contains("mark.")) {
                        out.left.push(left(&m, p, def.name_range.clone(), format!("is decorated with '{name}', which can change what calls pass")));
                    }
                }
                Err(e) if *d == f => return Err(e),
                Err(e) => out.left.push(left(&m, p, def.name_range.clone(), e)),
            }
        }
        // A call inside a call is changed on its own first: the outer one takes its new text.
        let mut calls = self.calls(g).await;
        calls.sort_by_key(|c| (c.file, c.range.len()));
        let mut inner: BTreeMap<usize, Vec<(Range<usize>, String)>> = BTreeMap::new();
        for c in &calls {
            let Some(m) = p.module(c.file) else { continue };
            if c.why == Some(Why::NoType) || c.why == Some(Why::OtherTypes) {
                out.left.push(left(&m, p, c.range.clone(), "may call it: the type is not known".into()));
                continue;
            }
            let body = edits.get(&c.file).cloned().unwrap_or_default();
            let done = inner.entry(c.file).or_default();
            match self.rewritten(&m, c, &shapes, &body, done) {
                Ok(Some((r, text))) => {
                    done.retain(|(x, _)| !(r.start <= x.start && x.end <= r.end));
                    done.push((r, text));
                    out.calls += 1;
                }
                Ok(None) => {}
                Err(e) => out.left.push(left(&m, p, c.range.clone(), e)),
            }
        }
        for (file, calls) in inner {
            let e = edits.entry(file).or_default();
            // Names renamed inside a rewritten call are in its new text already.
            e.retain(|(r, _)| !calls.iter().any(|(c, _)| c.start <= r.start && r.end <= c.end));
            e.extend(calls);
        }
        self.passed_on(g, &calls, &mut out).await;
        if let Some(family) = g.family.as_ref().filter(|_| !own_parameters(&g.name) && !sig::still_fits(&old, &new.params)) {
            let (has, unknown) = in_libraries(self, family, &g.name).await;
            let name = m.leaf(f.at).map_or(f.at..f.at, |n| n.byte_range());
            out.left.extend(has.iter().map(|c| left(&m, p, name.clone(), format!("overrides '{c}.{}' of a library, which calls it with the old parameters", g.name))));
            out.left.extend(unknown.iter().map(|b| left(&m, p, name.clone(), format!("nothing is known about the base '{b}': it may call it with the old parameters"))));
        }
        for (file, mut e) in edits {
            let Some(m) = p.module(file) else { continue };
            // One inside another is part of its text: a default value with a call in it.
            e.sort_by_key(|e| (e.0.start, std::cmp::Reverse(e.0.end)));
            e.dedup_by(|b, a| b.0.end <= a.0.end);
            let mut text = apply(&m.text, &e).ok_or("the changes overlap")?;
            // The documentation last, from the end of the file on: places before it stay.
            let mut defs: Vec<&(FuncId, Vec<String>)> = documented.iter().filter(|d| d.0.file == file).collect();
            defs.sort_by_key(|d| std::cmp::Reverse(d.0.at));
            for (d, dropped) in defs {
                let grow: isize = e.iter().filter(|(r, _)| r.end <= d.at).map(|(r, t)| t.len() as isize - r.len() as isize).sum();
                if let Some(t) = syntax::follow_signature(&text, d.at.saturating_add_signed(grow), dropped) {
                    text = t;
                }
            }
            if text == *m.text {
                continue;
            }
            let whole = syntax::parse_full(syntax::Lang::Python, &text, None).is_some_and(|t| !t.root_node().has_error());
            if !whole && !m.tree.root_node().has_error() {
                return Err(format!("{} would not be valid Python afterwards", p.rel(file)));
            }
            out.changes.push(Change { path: p.path(file), before: m.text.to_string(), after: text });
        }
        out.left.sort_by(|a, b| (&a.path, a.at.start).cmp(&(&b.path, b.at.start)));
        out.left.dedup();
        Ok(out)
    }

    /// The new arguments of a call by the first function of the group whose parameters fit;
    /// `None` when they stay as they are.
    fn rewritten(&self, m: &Module, c: &CallSite, shapes: &[Shape], body: &[(Range<usize>, String)], done: &[(Range<usize>, String)]) -> Result<Option<(Range<usize>, String)>, String> {
        let node = node_at(m, &c.range, "call").ok_or("the call was not found")?;
        let list = node.child_by_field_name("arguments").ok_or("the call has no arguments")?;
        // The call as it is after the changes inside its arguments.
        let mut within: Vec<(Range<usize>, String)> = body.iter().chain(done).filter(|(r, _)| list.start_byte() < r.start && r.end < list.end_byte()).cloned().collect();
        within.sort_by_key(|e| (e.0.start, std::cmp::Reverse(e.0.end)));
        within.dedup_by(|b, a| b.0.end <= a.0.end);
        let shifted: Vec<_> = within.iter().map(|(r, t)| (r.start - list.start_byte()..r.end - list.start_byte(), t.clone())).collect();
        let args = apply(m.src(list), &shifted).ok_or("the changes overlap")?;
        let text = format!("f{args}");
        let tree = syntax::parse_full(syntax::Lang::Python, &text, None).ok_or("cannot parse")?;
        let mut call = sig::call_at(&tree, &text, 0).ok_or("has arguments that are not a list")?;
        let first = if c.partial && !call.args.is_empty() { Some(call.args.remove(0)) } else { None };
        let mut error = String::new();
        for s in shapes {
            if !s.renames.is_empty() && call.args.iter().any(|a| a.value.starts_with("**")) {
                error = "passes a **mapping that can have the old names".into();
                continue;
            }
            let skip = c.bound && s.old.first().is_some_and(|p| p.kind == ParamKind::Plain);
            let call = sig::call_renamed(&call, &s.renames);
            match sig::rewrite_args(&s.old, &s.new, &call, skip) {
                Ok(new) => {
                    let same = sig::rewrite_args(&s.old, &s.old, &call, skip).is_ok_and(|o| o == new) && call.args.iter().all(|a| a.keyword.as_ref().is_none_or(|k| !s.renames.iter().any(|r| r.1 == *k)));
                    if same {
                        return Ok(None);
                    }
                    if c.partial {
                        // What the later call adds goes on by position.
                        let by_position = |l: &[Param]| l.iter().filter(|p| p.kind == ParamKind::Plain).map(|p| p.name.clone()).collect::<Vec<_>>();
                        let (o, n) = (by_position(&s.old), by_position(&s.new));
                        if !n.starts_with(&o[..]) && !o.starts_with(&n[..]) {
                            return Err("gives the function some of its arguments ahead".into());
                        }
                    }
                    let first = first.as_ref().map(|f| if new.is_empty() { f.value.clone() } else { format!("{}, ", f.value) }).unwrap_or_default();
                    return Ok(Some((list.start_byte() + 1..list.end_byte() - 1, format!("{first}{new}"))));
                }
                Err(e) if error.is_empty() => error = e,
                Err(_) => {}
            }
        }
        Err(error)
    }

    /// Places that pass the function on without calling it.
    async fn passed_on(&self, g: &Group, calls: &[CallSite], out: &mut SignatureChange) {
        let p = self.project;
        let uses = match (&g.family, g.defs.first()) {
            (Some(f), _) => self.member(f).await,
            (None, Some(d)) => self.under_any_name(d.file, &g.name).await,
            _ => return,
        };
        for u in uses.into_iter().filter(|u| u.role == Role::Use && u.why.is_none()) {
            let Some(m) = p.module(u.file) else { continue };
            let Some(n) = m.leaf(u.range.start) else { continue };
            let called = calls.iter().any(|c| c.file == u.file && c.range.contains(&u.range.start) && node_at(&m, &c.range, "call").is_some_and(|k| {
                let f = if c.partial { k.child_by_field_name("arguments").and_then(|a| a.named_child(0)) } else { k.child_by_field_name("function") };
                f.is_some_and(|f| f.end_byte() == u.range.end)
            }));
            let value = if crate::uses::object_of(n).is_some() { n.parent().unwrap_or(n) } else { n };
            let given = value.parent().is_some_and(|p| {
                matches!(p.kind(), "argument_list" | "keyword_argument" | "assignment" | "return_statement" | "list" | "tuple" | "pair" | "set" | "expression_list" | "conditional_expression")
            });
            if !called && given {
                out.left.push(left(&m, p, u.range, "passes the function on: whoever calls it there passes the old arguments".into()));
            }
        }
    }
}

fn left(m: &Module, p: &Project, at: Range<usize>, why: String) -> Left {
    Left { path: p.path(m.file), line: m.pos(at.start).line, at, why }
}
