//! Rename: the edits for everything found, and what speaks against them.

use crate::project::Project;
use crate::target::{Found, Target};
use crate::uses::{object_of, Role, Use};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use syntax::ScopeKind;

/// Words that cannot be names. `match`, `case`, `type` and `_` can.
const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "finally", "for", "from",
    "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield",
];

/// Whether Python takes the word as a name.
pub fn is_name(word: &str) -> bool {
    let mut c = word.chars();
    c.next().is_some_and(|c| c.is_alphabetic() || c == '_') && c.all(|c| c.is_alphanumeric() || c == '_') && !KEYWORDS.contains(&word)
}

/// Something that speaks against a new name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Conflict {
    /// The class, or one it inherits from or that inherits from it, has the name.
    InClass { class: String, file: usize, at: usize },
    /// The module has the name.
    InModule { file: usize, at: usize },
    /// The function has the name.
    InFunction { file: usize, at: usize },
    /// A place that would mean something else afterwards: a nearer name hides the new one.
    Hidden { file: usize, at: usize },
}

impl Conflict {
    pub fn place(&self) -> (usize, usize) {
        match self {
            Conflict::InClass { file, at, .. } | Conflict::InModule { file, at } | Conflict::InFunction { file, at } | Conflict::Hidden { file, at } => (*file, *at),
        }
    }
}

/// What the new name would run into.
pub fn conflicts(p: &Project, target: &Target, found: &Found, new: &str) -> Vec<Conflict> {
    let mut out = BTreeSet::new();
    if let Some(family) = &found.family {
        let mut classes: HashSet<_> = family.all.clone();
        for c in &family.all {
            classes.extend(p.ancestors(*c).0);
        }
        for c in classes {
            if let Some(r) = p.members(c, new).first() {
                out.insert(Conflict::InClass { class: p.class_name(c), file: c.file, at: r.start });
            }
        }
    }
    let own = matches!(target, Target::Param { .. } | Target::Local { .. } | Target::Fixture { .. });
    let mut files: BTreeMap<usize, Vec<&Use>> = BTreeMap::new();
    for u in found.uses.iter().filter(|u| u.why.is_none() && !matches!(u.role, Role::Keyword | Role::Text | Role::KeepLocal)) {
        files.entry(u.file).or_default().push(u);
    }
    for (file, uses) in files {
        let Some(m) = p.module(file) else { continue };
        let named = m.variables(new);
        if named.is_empty() {
            continue;
        }
        let old = m.variables(target.name());
        for u in uses {
            let Some(n) = m.leaf(u.range.start) else { continue };
            if object_of(n).is_some() {
                continue;
            }
            let Some(v) = old.iter().find(|v| v.uses.iter().any(|x| x.range == u.range)) else { continue };
            for other in named.iter() {
                let at = other.uses.first().map_or(0, |u| u.range.start);
                if other.is_bound() && other.kind == v.kind && other.scope == v.scope {
                    out.insert(match v.kind {
                        ScopeKind::Module => Conflict::InModule { file, at },
                        ScopeKind::Function => Conflict::InFunction { file, at },
                        // Told above, with the class.
                        ScopeKind::Class => continue,
                    });
                } else if other.is_bound() && other.kind != ScopeKind::Module && inside(&other.scope, &v.scope) && other.scope.contains(&u.range.start) {
                    // Between the variable and its use something else has the new name.
                    out.insert(Conflict::Hidden { file, at: u.range.start });
                } else if v.kind != ScopeKind::Class && (other.kind == ScopeKind::Module || inside(&v.scope, &other.scope)) && !same_scope(other, v) {
                    // A use of the outer or built-in name would become one of ours.
                    let taken = other.uses.iter().find(|x| v.scope.contains(&x.range.start) && (own || v.kind == ScopeKind::Module || v.kind == ScopeKind::Function));
                    if let Some(x) = taken.filter(|x| !x.binds || other.kind != ScopeKind::Module) {
                        out.insert(Conflict::Hidden { file, at: x.range.start });
                    }
                }
            }
        }
    }
    out.into_iter().collect()
}

fn same_scope(a: &syntax::Variable, b: &syntax::Variable) -> bool {
    a.kind == b.kind && a.scope == b.scope
}

fn inside(a: &Range<usize>, b: &Range<usize>) -> bool {
    b.start <= a.start && a.end <= b.end && a != b
}

/// Changes of files: byte ranges in the texts the project was read with, in order.
pub type Edits = BTreeMap<usize, Vec<(Range<usize>, String)>>;

pub fn edits(uses: &[Use], old: &str, new: &str) -> Edits {
    let mut out = Edits::new();
    for u in uses {
        out.entry(u.file).or_default().push((u.range.clone(), u.role.text(old, new)));
    }
    for v in out.values_mut() {
        v.sort_by_key(|e| e.0.start);
        v.dedup_by(|b, a| b.0.start < a.0.end || b.0 == a.0);
    }
    out
}

/// A file before and after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    /// The text the change was made for, with `\n`: another one at the time of writing means
    /// that the file was changed meanwhile.
    pub before: String,
    pub after: String,
}

/// The new texts. A file that parsed before and would not afterwards is an error: nothing
/// must be written then.
pub fn changes(p: &Project, edits: &Edits) -> Result<Vec<Change>, PathBuf> {
    let mut out = Vec::new();
    for (&file, edits) in edits {
        let Some(m) = p.module(file) else { return Err(p.path(file)) };
        let after = apply(&m.text, edits).ok_or_else(|| p.path(file))?;
        if after == *m.text {
            continue;
        }
        let whole = file >= p.len() || syntax::parse_full(syntax::Lang::Python, &after, None).is_some_and(|t| !t.root_node().has_error());
        if !whole && !m.tree.root_node().has_error() {
            return Err(p.path(file));
        }
        out.push(Change { path: p.path(file), before: m.text.to_string(), after });
    }
    Ok(out)
}

/// The text with edits that are in order and do not overlap; `None` when they are not.
pub fn apply(text: &str, edits: &[(Range<usize>, String)]) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (r, new) in edits {
        out.push_str(text.get(at..r.start)?);
        out.push_str(new);
        at = r.end.max(at);
    }
    out.push_str(text.get(at..)?);
    Some(out)
}
