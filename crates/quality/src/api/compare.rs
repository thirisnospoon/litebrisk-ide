//! Two versions of a package against each other, and against what a project uses.

use super::{is_public, Call, Class, Found, Function, How, Item, Package, Param, Use, UseKind};
use i18n::{tr, trf};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// It fails.
    Breaks,
    /// It goes on, and may do something else.
    Changes,
    /// It goes on, with a warning that this goes away.
    Warns,
}

/// A place of the project that uses what is different.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub rel: String,
    pub line: usize,
    pub col: usize,
    /// `pkg.Client.send`
    pub path: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub text: String,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    /// The most serious first, then by file and line.
    pub findings: Vec<Finding>,
    /// Uses that were compared.
    pub compared: usize,
    /// Uses that cannot be compared without running the code: file, line, what.
    pub unseen: Vec<(String, usize, String)>,
    /// Of the whole public API.
    pub removed: Vec<Change>,
    pub changed: Vec<Change>,
    pub added: Vec<String>,
}

fn plain(path: &str) -> String {
    path.replace("()", "")
}

fn signature(params: &[Param]) -> String {
    let mut out: Vec<String> = Vec::new();
    let positional = params.iter().filter(|p| p.how == How::Position).count();
    let mut star = false;
    for (i, p) in params.iter().enumerate() {
        if p.how == How::Name && !star {
            out.push("*".into());
            star = true;
        }
        star |= p.how == How::Args;
        let mark = match p.how {
            How::Args => "*",
            How::Kwargs => "**",
            _ => "",
        };
        out.push(match &p.default {
            Some(d) => format!("{mark}{}={d}", p.name),
            None => format!("{mark}{}", p.name),
        });
        if positional > 0 && i + 1 == positional {
            out.push("/".into());
        }
    }
    format!("({})", out.join(", "))
}

fn by_position(f: &Function) -> Vec<&Param> {
    f.params.iter().filter(|p| matches!(p.how, How::Position | How::Any)).collect()
}

fn has(f: &Function, how: How) -> bool {
    f.params.iter().any(|p| p.how == how)
}

/// Why Python refuses `c`.
fn refused(f: &Function, c: &Call) -> Option<String> {
    let places = by_position(f);
    for k in &c.keywords {
        match f.params.iter().find(|p| p.name == *k && !matches!(p.how, How::Args | How::Kwargs)) {
            Some(p) if p.how == How::Position && !has(f, How::Kwargs) => return Some(trf("'{name}' can be given by position only", &[("name", k)])),
            None if !has(f, How::Kwargs) => return Some(trf("the parameter '{name}' is gone", &[("name", k)])),
            _ => {}
        }
    }
    if c.positional > places.len() && !has(f, How::Args) {
        return Some(match f.params.iter().filter(|p| p.how == How::Name).nth(c.positional - places.len() - 1) {
            Some(p) => trf("'{name}' can be given by name only", &[("name", &p.name)]),
            None => trf("takes {n} arguments by position, {given} are given", &[("n", &places.len().to_string()), ("given", &c.positional.to_string())]),
        });
    }
    if c.spread {
        return None;
    }
    let given = |p: &Param| places.iter().position(|x| x.name == p.name).is_some_and(|i| i < c.positional) || c.keywords.contains(&p.name);
    f.params.iter().find(|p| p.required() && !given(p)).map(|p| trf("'{name}' has to be given", &[("name", &p.name)]))
}

/// What an accepted call gets that it did not get before.
fn different(old: &Function, new: &Function, c: &Call) -> Option<String> {
    let (a, b) = (by_position(old), by_position(new));
    for i in 0..c.positional.min(a.len()).min(b.len()) {
        // Another name at the same place is a rename; a name that is somewhere else is not.
        if a[i].name != b[i].name && (b.iter().any(|p| p.name == a[i].name) || a.iter().any(|p| p.name == b[i].name)) {
            let args = [("n", (i + 1).to_string()), ("new", b[i].name.clone()), ("old", a[i].name.clone())];
            return Some(trf("argument {n} is '{new}' now, it was '{old}'", &args.each_ref().map(|(k, v)| (*k, v.as_str()))));
        }
    }
    if c.spread {
        return None;
    }
    let given = |p: &Param| a.iter().position(|x| x.name == p.name).is_some_and(|i| i < c.positional) || c.keywords.contains(&p.name);
    old.params.iter().filter(|p| !given(p)).find_map(|p| {
        let (was, is) = (p.default.as_ref()?, new.params.iter().find(|q| q.name == p.name)?.default.as_ref()?);
        // Stubs write `...`.
        (was != is && was != "..." && is != "...").then(|| trf("'{name}' is {new} when it is not given, it was {old}", &[("name", &p.name), ("new", is), ("old", was)]))
    })
}

fn warning(old: &Option<String>, new: &Option<String>) -> Option<String> {
    let w = new.as_ref().filter(|_| old.is_none())?;
    Some(if w.is_empty() { tr("may warn that it goes away").into() } else { trf("may warn that it goes away: {text}", &[("text", w)]) })
}

fn call(old: &Function, new: &Function, c: &Call) -> Option<(Severity, String)> {
    if old.overloads || new.overloads {
        return None;
    }
    // A call the old version does not take either was read wrong, or is broken already.
    if refused(old, c).is_some() {
        return None;
    }
    if let Some(why) = refused(new, c) {
        return Some((Severity::Breaks, why));
    }
    different(old, new, c).map(|d| (Severity::Changes, d))
}

fn function(old: &Function, new: &Function, kind: &UseKind) -> Option<(Severity, String)> {
    if old.property != new.property {
        let text = if new.property { tr("is a property now: it is not called") } else { tr("is a method now: it has to be called") };
        return Some((Severity::Breaks, text.into()));
    }
    match kind {
        UseKind::Call(c) => {
            if old.is_async != new.is_async {
                let text = if new.is_async { tr("is async now: it has to be awaited") } else { tr("is not async any more: it cannot be awaited") };
                return Some((Severity::Breaks, text.into()));
            }
            call(old, new, c).or_else(|| warning(&old.warns, &new.warns).map(|w| (Severity::Warns, w)))
        }
        UseKind::Override => {
            let names = |f: &Function| f.params.iter().map(|p| (p.name.clone(), p.how)).collect::<Vec<_>>();
            (!old.overloads && !new.overloads && names(old) != names(new))
                .then(|| (Severity::Changes, trf("overridden here; it is called with {new} now, it was {old}", &[("new", &signature(&new.params)), ("old", &signature(&old.params))])))
        }
        _ => None,
    }
}

/// Where a name that is gone may be now.
fn instead(old: &Package, new: &Package, missing: &str) -> Option<String> {
    let (container, name) = missing.rsplit_once('.')?;
    // The same name, defined somewhere else.
    let same = |i: &Item| matches!((i, old.find(missing)), (Item::Function(_), Found::Item(Item::Function(_), _)) | (Item::Class(_), Found::Item(Item::Class(_), _)));
    let moved = new.modules.iter().filter(|(m, _)| m.split('.').all(is_public) && *m != container).find(|(_, x)| x.names.get(name).is_some_and(same));
    if let Some((m, _)) = moved {
        return Some(trf("there is {path} now", &[("path", &format!("{m}.{name}"))]));
    }
    // One that is new beside it and takes the same, or is spelled the same.
    let names = |p: &Package| -> BTreeMap<String, Item> {
        match p.find(container) {
            Found::Module => p.modules.get(container).map(|m| m.names.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default(),
            Found::Item(Item::Class(c), _) => c.members.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            _ => BTreeMap::new(),
        }
    };
    let before = names(old);
    let Some(Item::Function(was)) = before.get(name) else { return None };
    let bare = |s: &str| s.replace('_', "").to_lowercase();
    let candidates: Vec<String> = names(new)
        .into_iter()
        .filter(|(k, _)| is_public(k) && !before.contains_key(k))
        .filter(|(k, v)| bare(k) == bare(name) || matches!(v, Item::Function(f) if !was.params.is_empty() && f.params == was.params))
        .map(|(k, _)| k)
        .collect();
    match candidates.as_slice() {
        [one] => Some(trf("perhaps it is '{name}' now", &[("name", one)])),
        _ => None,
    }
}

fn judge(old: &Package, new: &Package, u: &Use) -> Result<Option<(Severity, String, String)>, ()> {
    let path = plain(&u.path);
    let gone = |missing: String| {
        let mut text = if u.kind == UseKind::Override { tr("is gone from the base class: nothing calls it") } else { tr("is gone") }.to_string();
        if let Some(i) = instead(old, new, &missing) {
            text = format!("{text}; {i}");
        }
        let severity = if u.kind == UseKind::Override { Severity::Changes } else { Severity::Breaks };
        Ok(Some((severity, missing, text)))
    };
    let (a, module) = match old.find(&u.path) {
        // Not there in the installed version either: the project's own trouble.
        Found::Missing(_) => return Ok(None),
        Found::Unseen if u.kind == UseKind::Override => return Ok(None),
        Found::Unseen => return Err(()),
        Found::Module => {
            return match new.find(&u.path) {
                Found::Missing(m) => gone(m),
                _ if u.kind == UseKind::Star => Err(()),
                _ => Ok(None),
            };
        }
        Found::Item(i, m) => (i, m),
    };
    let (b, new_module) = match new.find(&u.path) {
        Found::Missing(m) => return gone(m),
        Found::Unseen => return Err(()),
        Found::Module => return Ok(None),
        Found::Item(i, m) => (i, m),
    };
    let found = match (a, b) {
        (Item::Function(a), Item::Function(b)) => function(a, b, &u.kind),
        (Item::Class(a), Item::Class(b)) => match &u.kind {
            UseKind::Call(c) => class_call(old, new, (a, &module), (b, &new_module), c),
            _ => None,
        },
        _ => None,
    };
    Ok(found.map(|(s, t)| (s, path, t)))
}

fn class_call(old: &Package, new: &Package, a: (&Class, &str), b: (&Class, &str), c: &Call) -> Option<(Severity, String)> {
    let made = old.constructor(a.0, a.1).zip(new.constructor(b.0, b.1)).and_then(|(x, y)| call(&x, &y, c).or_else(|| warning(&x.warns, &y.warns).map(|w| (Severity::Warns, w))));
    made.or_else(|| warning(&a.0.warns, &b.0.warns).map(|w| (Severity::Warns, w)))
}

/// The public functions, classes and their methods, each under its shortest path.
fn public(p: &Package) -> BTreeMap<String, &Item> {
    let mut shortest: BTreeMap<String, (String, &Item)> = BTreeMap::new();
    for (name, m) in p.modules.iter().filter(|(n, _)| n.split('.').all(|x| is_public(x) && !matches!(x, "tests" | "test" | "conftest"))) {
        let listed: Vec<&String> = match &m.exports {
            Some(e) => e.iter().collect(),
            None => m.names.keys().filter(|n| is_public(n) && !n.starts_with("__")).collect(),
        };
        for n in listed {
            let path = format!("{name}.{n}");
            // An `import` of another package is not the module's API.
            let Found::Item(item @ (Item::Function(_) | Item::Class(_)), at) = p.find(&path) else { continue };
            let own = format!("{at}.{}", item_name(m, n));
            let known = shortest.entry(own).or_insert_with(|| (path.clone(), item));
            if (path.matches('.').count(), &path) < (known.0.matches('.').count(), &known.0) {
                known.0 = path;
            }
        }
    }
    let mut out = BTreeMap::new();
    for (path, item) in shortest.into_values() {
        if let Item::Class(c) = item {
            out.extend(c.members.iter().filter(|(n, i)| !n.starts_with('_') && matches!(i, Item::Function(_))).map(|(n, i)| (format!("{path}.{n}"), i)));
        }
        out.insert(path, item);
    }
    out
}

/// The name `n` has where it is defined.
fn item_name<'a>(m: &'a super::Module, n: &'a str) -> &'a str {
    match m.names.get(n) {
        Some(Item::From(_, own)) if !own.is_empty() => own,
        _ => n,
    }
}

/// `uses`: by file.
pub fn compare(old: &Package, new: &Package, uses: &[(String, Vec<Use>)]) -> Report {
    let mut r = Report::default();
    let mut said = HashSet::new();
    for (rel, list) in uses {
        for u in list {
            match judge(old, new, u) {
                Err(()) => {
                    let what = if u.kind == UseKind::Star { format!("from {} import *", u.path) } else { plain(&u.path) };
                    r.unseen.push((rel.clone(), u.line, what));
                }
                Ok(found) => {
                    r.compared += 1;
                    let Some((severity, path, text)) = found else { continue };
                    // `x.a.b` and `x.a.c` on one line, with `x.a` gone.
                    if said.insert((rel.clone(), u.line, path.clone(), text.clone())) {
                        r.findings.push(Finding { severity, rel: rel.clone(), line: u.line, col: u.col, path, text });
                    }
                }
            }
        }
    }
    r.findings.sort_by(|a, b| (a.severity, &a.rel, a.line, a.col).cmp(&(b.severity, &b.rel, b.line, b.col)));
    let (before, after) = (public(old), public(new));
    for (path, a) in &before {
        match new.find(path) {
            Found::Missing(m) if m == *path => r.removed.push(Change { path: path.clone(), text: instead(old, new, path).unwrap_or_default() }),
            Found::Item(b, _) => {
                if let (Item::Function(a), Item::Function(b)) = (a, b) {
                    if a.params != b.params && !a.overloads && !b.overloads {
                        r.changed.push(Change { path: path.clone(), text: format!("{} → {}", signature(&a.params), signature(&b.params)) });
                    }
                }
            }
            _ => {}
        }
    }
    r.added = after.keys().filter(|p| matches!(old.find(p), Found::Missing(m) if m == **p)).cloned().collect();
    r
}
