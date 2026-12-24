//! Members that a library looks up by their names: `filter(name__startswith=…)`, `"-name"`,
//! the lists of a serializer, `{{ person.name }}` in a template. Few of these places say which
//! class they are about, so most are possible ones.

use crate::classes::{ClassId, Family};
use crate::project::{Module, Thing};
use crate::uses::{argument_of, callee, content, in_list_of_names, is_docstring, object_of, Finder, Role, Use, Why};
use std::ops::Range;
use syntax::Node;

/// Methods of a query that take names of fields as keywords.
const BY_KEYWORD: &[&str] = &[
    "filter", "exclude", "get", "create", "get_or_create", "update_or_create", "update", "aget", "acreate", "aget_or_create", "aupdate_or_create", "aupdate",
];
/// Methods of a query that take names of fields as strings.
const BY_STRING: &[&str] = &["order_by", "values", "values_list", "only", "defer", "select_related", "prefetch_related", "distinct", "earliest", "latest"];
/// Methods that give a query of the same class.
const SAME: &[&str] = &[
    "all", "filter", "exclude", "order_by", "reverse", "distinct", "select_related", "prefetch_related", "only", "defer", "using", "select_for_update", "annotate",
];

/// The name in a lookup: `-name`, `name__icontains`, `author__name`, `author.name`, `name_id`.
fn part(lookup: &str, name: &str) -> Option<Range<usize>> {
    let body = lookup.trim_start_matches(['-', '+', '=', '^', '@', '$']);
    if body.starts_with("__") || !body.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.')) {
        return None;
    }
    let ends = |rest: &str| rest.is_empty() || rest.starts_with("__") || rest.starts_with('.');
    let found = body.match_indices(name).map(|m| m.0).find(|&i| {
        let (before, after) = (&body[..i], &body[i + name.len()..]);
        (before.is_empty() || before.ends_with("__") || before.ends_with('.')) && (ends(after) || after.strip_prefix("_id").is_some_and(ends))
    })?;
    let start = lookup.len() - body.len() + found;
    Some(start..start + name.len())
}

/// The name in a member a library makes from it, or finds by it: `get_name_display`.
fn made_from(word: &str, name: &str) -> Option<Range<usize>> {
    let around = [("get_", "_display"), ("get_next_by_", ""), ("get_previous_by_", ""), ("validate_", ""), ("clean_", ""), ("", "_id")];
    let (before, _) = around.into_iter().find(|(b, a)| word.strip_prefix(b).and_then(|w| w.strip_suffix(a)) == Some(name))?;
    Some(before.len()..before.len() + name.len())
}

fn assigned(m: &Module, at: usize) -> Option<Node<'_>> {
    m.leaf(at)?.parent().filter(|a| a.kind() == "assignment")?.child_by_field_name("right")
}

impl Finder<'_> {
    /// Whether a class of the family inherits from a package that is not Python's own: only
    /// such a base can look for the members of its subclasses.
    fn library_base(&self, family: &Family, wanted: impl Fn(&str) -> bool) -> bool {
        family.outside.iter().any(|o| {
            let bases = self.project.bases(o.class);
            bases.iter().filter(|b| b.range == o.range).flat_map(|b| &b.things).any(|t| matches!(t, Thing::Outside(n) if wanted(n)))
        })
    }

    /// The places that look the member up by its name.
    pub(crate) fn lookups(&self, family: &Family) -> Vec<Use> {
        let p = self.project;
        let name = family.name.as_str();
        if name.starts_with('_') || !self.library_base(family, |n| !n.starts_with("builtins.") && !index::imports::is_stdlib(n)) {
            return Vec::new();
        }
        let model = self.library_base(family, |n| n.starts_with("django."));
        let mut out = p.scan_part(name, |m| {
            // A migration tells what the name was then.
            if p.rel(m.file).split('/').any(|d| d == "migrations") {
                return Vec::new();
            }
            let places = memchr::memmem::find_iter(m.text.as_bytes(), name.as_bytes());
            places.filter_map(|i| self.lookup_at(m, i, family, model)).collect()
        });
        out.extend(p.scan_templates(name, |m| in_template(m, name)));
        out
    }

    fn lookup_at(&self, m: &Module, i: usize, family: &Family, model: bool) -> Option<Use> {
        let name = family.name.as_str();
        let n = m.leaf(i)?;
        let range = i..i + name.len();
        let found = |sure: bool, role| Some(if sure { Use::sure(m.file, range.clone(), role) } else { Use::maybe(m.file, range.clone(), role, Why::Lookup) });
        let here = |start: usize, r: Range<usize>| start + r.start == i;
        if n.kind() == "identifier" {
            let word = m.src(n);
            let parent = n.parent()?;
            if parent.kind() == "keyword_argument" && parent.child_by_field_name("name") == Some(n) {
                part(word, name).filter(|r| here(n.start_byte(), r.clone()))?;
                let call = argument_of(parent.child_by_field_name("value")?)?;
                let sure = model && word.starts_with(name) && self.is_query(m, call, family, BY_KEYWORD);
                return if sure || self.takes_lookups(m, call, family) { found(sure, Role::Keyword) } else { None };
            }
            if word == name {
                // A field of a serializer or form for the class.
                let own = parent.kind() == "assignment" && parent.child_by_field_name("left") == Some(n);
                let class = m.class_around(n).filter(|c| own && !family.all.contains(c))?;
                return if self.is_for(class, family) { found(false, Role::Definition) } else { None };
            }
            let defined = parent.kind() == "function_definition" && parent.child_by_field_name("name") == Some(n);
            made_from(word, name).filter(|r| here(n.start_byte(), r.clone()) && (defined || object_of(n).is_some()))?;
            return found(false, Role::Use);
        }
        let s = n.parent().filter(|s| n.kind() == "string_content" && s.kind() == "string" && !is_docstring(*s))?;
        let whole = content(m, s);
        let r = part(whole, name).filter(|r| here(n.start_byte(), r.clone()))?;
        let first = whole[..r.start].bytes().all(|b| b == b'-');
        let sure = model && first && (self.in_meta(m, s, family) || argument_of(s).is_some_and(|c| s.parent().is_some_and(|a| a.kind() == "argument_list") && self.is_query(m, c, family, BY_STRING)));
        found(sure, Role::Text)
    }

    /// `Person.objects.filter(…).order_by(…)`: a query of the family's class from its start on.
    fn is_query(&self, m: &Module, call: Node, family: &Family, methods: &[&str]) -> bool {
        if !methods.contains(&callee(m, call)) {
            return false;
        }
        let mut f = call.child_by_field_name("function");
        while let Some(o) = f.filter(|f| f.kind() == "attribute").and_then(|f| f.child_by_field_name("object")) {
            match o.kind() {
                "call" if SAME.contains(&callee(m, o)) => f = o.child_by_field_name("function"),
                "attribute" if o.child_by_field_name("attribute").is_some_and(|a| m.src(a) == "objects") => {
                    let things = o.child_by_field_name("object").map(|c| self.project.eval(m, c)).unwrap_or_default();
                    return !things.is_empty() && things.iter().all(|t| matches!(t, Thing::Class(c) if family.all.contains(c)));
                }
                _ => return false,
            }
        }
        false
    }

    /// Whether the keywords of a call can be names of fields; those of the project's own
    /// functions and of most of a library's are their parameters.
    fn takes_lookups(&self, m: &Module, call: Node, family: &Family) -> bool {
        let Some(f) = call.child_by_field_name("function") else { return false };
        if !matches!(f.kind(), "identifier" | "attribute") {
            return true;
        }
        self.project.eval(m, f).iter().any(|t| match t {
            Thing::Outside(n) => n.rsplit('.').next().is_some_and(|last| last == "Q" || BY_KEYWORD.contains(&last)),
            Thing::Class(c) => !family.all.contains(c) && self.project.provider(*c, "__init__").is_none() && !self.project.ancestors(*c).1.is_empty(),
            Thing::Unknown => true,
            Thing::Module(_) | Thing::Name { .. } => false,
        })
    }

    /// The class says that it is about one of the family: `class Meta: model = Person`.
    fn is_for(&self, c: ClassId, family: &Family) -> bool {
        let p = self.project;
        let Some(meta) = p.nested_class(c, "Meta") else { return false };
        let Some(m) = p.module(meta.file) else { return false };
        let models = p.members(meta, "model").into_iter().filter_map(|r| assigned(&m, r.start));
        models.flat_map(|e| p.eval(&m, e)).any(|t| matches!(t, Thing::Class(c) if family.all.contains(&c)))
    }

    /// The string is in a list of fields in the `class Meta` of the class, or of a serializer
    /// or form that has no such field of its own.
    fn in_meta(&self, m: &Module, s: Node, family: &Family) -> bool {
        let Some(meta) = m.class_around(s).filter(|c| self.project.class_name(*c) == "Meta") else { return false };
        let Some(outer) = m.class_node(meta.at).and_then(|n| m.class_around(n)) else { return false };
        if family.all.contains(&outer) {
            return in_list_of_names(m, s, &["ordering", "unique_together", "index_together", "get_latest_by"]);
        }
        in_list_of_names(m, s, &["fields", "exclude", "read_only_fields"]) && self.is_for(outer, family) && self.project.provider(outer, &family.name).is_none()
    }
}

/// `.name` inside `{{ … }}` and `{% … %}`.
fn in_template(m: &Module, name: &str) -> Vec<Use> {
    let text = &*m.text;
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(open) = text[at..].find("{{").into_iter().chain(text[at..].find("{%")).min().map(|i| at + i) {
        let close = if text[open..].starts_with("{{") { "}}" } else { "%}" };
        let end = text[open..].find(close).map_or(text.len(), |i| open + i);
        for (i, _) in text[open..end].match_indices('.') {
            let start = open + i + 1;
            let word = &text[start..end];
            let word = &word[..word.find(|c| !ident(c)).unwrap_or(word.len())];
            let r = if word == name { Some(0..name.len()) } else { made_from(word, name) };
            out.extend(r.map(|r| Use::maybe(m.file, start + r.start..start + r.end, Role::Text, Why::Lookup)));
        }
        at = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_lookups() {
        let of = |l: &str| part(l, "name").map(|r| r.start);
        assert_eq!([of("name"), of("-name"), of("name__icontains"), of("author__name"), of("author.name"), of("name_id")], [Some(0), Some(1), Some(0), Some(8), Some(7), Some(0)]);
        assert_eq!([of("__name__"), of("surname"), of("name_of"), of("the name"), of("first_name__name")], [None, None, None, None, Some(12)]);
        assert_eq!(made_from("get_name_display", "name"), Some(4..8));
        assert_eq!(made_from("get_name", "name"), None);
    }
}
