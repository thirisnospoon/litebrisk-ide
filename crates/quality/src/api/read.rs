//! One module's names from its syntax tree.

use super::{Class, Function, How, Item, Module, Param};
use std::collections::HashMap;
use tree_sitter::Node;

/// `if` and `try` around definitions are looked into this deep.
const NESTED: usize = 8;
/// Of a default value or a warning.
const LONG: usize = 120;

pub(super) fn module(text: &str, name: &str, is_package: bool) -> Module {
    let mut m = Module::default();
    let Some(tree) = syntax::parse_full(syntax::Lang::Python, text, None) else {
        m.dynamic = true;
        return m;
    };
    let r = Reader { text, module: name, is_package };
    r.block(tree.root_node(), &mut m, NESTED);
    // Names of a file that does not parse may be missing from what was read.
    m.dynamic |= tree.root_node().has_error() || m.names.contains_key("__getattr__");
    m
}

struct Reader<'a> {
    text: &'a str,
    module: &'a str,
    is_package: bool,
}

fn children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.named_children(&mut c).collect()
}

fn short(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > LONG { s.chars().take(LONG).chain(['…']).collect() } else { s }
}

impl<'a> Reader<'a> {
    fn src(&self, n: Node) -> &'a str {
        self.text.get(n.byte_range()).unwrap_or_default()
    }

    /// The module a `from` import names, from the outermost package.
    fn absolute(&self, from: &str) -> String {
        let dots = from.bytes().take_while(|b| *b == b'.').count();
        if dots == 0 {
            return from.to_string();
        }
        let mut parts: Vec<&str> = self.module.split('.').collect();
        // The dots count from the package; a package's own file is one already.
        let up = dots - usize::from(self.is_package);
        parts.truncate(parts.len().saturating_sub(up));
        parts.extend(from[dots..].split('.').filter(|p| !p.is_empty()));
        parts.join(".")
    }

    fn block(&self, block: Node, m: &mut Module, deep: usize) {
        for n in children(block) {
            match n.kind() {
                "function_definition" | "class_definition" | "decorated_definition" => self.define(n, &mut m.names),
                "import_statement" => {
                    for c in children(n) {
                        if let (Some(name), Some(alias)) = (c.child_by_field_name("name"), c.child_by_field_name("alias")) {
                            m.names.insert(self.src(alias).into(), Item::From(self.src(name).into(), String::new()));
                        } else {
                            let first = self.src(c).split('.').next().unwrap_or_default();
                            // `import pkg.sub` in `pkg`: the name is the package's own.
                            m.names.entry(first.into()).or_insert_with(|| Item::From(first.into(), String::new()));
                        }
                    }
                }
                "import_from_statement" => self.import_from(n, m),
                "expression_statement" => self.assign(n, m),
                "type_alias_statement" => {
                    if let Some(l) = n.child_by_field_name("left") {
                        let name = self.src(l).split('[').next().unwrap_or_default().trim();
                        m.names.insert(name.into(), Item::Value);
                    }
                }
                "if_statement" | "try_statement" | "else_clause" | "elif_clause" | "except_clause" | "finally_clause" | "with_statement" | "block" if deep > 0 => self.block(n, m, deep - 1),
                _ => {}
            }
        }
    }

    fn import_from(&self, n: Node, m: &mut Module) {
        let Some(from) = n.child_by_field_name("module_name") else { return };
        let from = self.absolute(self.src(from));
        let mut c = n.walk();
        if children(n).iter().any(|x| x.kind() == "wildcard_import") {
            m.stars.push(from);
            return;
        }
        for x in n.children_by_field_name("name", &mut c) {
            let (name, bound) = match (x.child_by_field_name("name"), x.child_by_field_name("alias")) {
                (Some(n), Some(a)) => (self.src(n), self.src(a)),
                _ => (self.src(x), self.src(x)),
            };
            // `try: from a import x / except ImportError: from b import x`: the first counts.
            m.names.entry(bound.into()).or_insert_with(|| Item::From(from.clone(), name.into()));
        }
    }

    fn assign(&self, n: Node, m: &mut Module) {
        let Some(a) = n.named_child(0) else { return };
        if !matches!(a.kind(), "assignment" | "augmented_assignment") {
            if a.kind() == "call" && self.src(a).starts_with("__all__.") {
                self.strings(a, m);
            }
            return;
        }
        let Some(left) = a.child_by_field_name("left") else { return };
        if self.src(left) == "__all__" {
            self.strings(a, m);
        }
        let targets = if left.kind() == "identifier" { vec![left] } else { children(left) };
        for t in targets.into_iter().filter(|t| t.kind() == "identifier") {
            // `new_name = old_name`: the same thing under another name.
            let same = a.child_by_field_name("right").filter(|r| r.kind() == "identifier" && left.kind() == "identifier").and_then(|r| m.names.get(self.src(r)).cloned());
            m.names.entry(self.src(t).into()).or_insert_with(|| same.unwrap_or(Item::Value));
        }
    }

    /// The strings of `__all__ = […]`.
    fn strings(&self, n: Node, m: &mut Module) {
        let mut all = m.exports.take().unwrap_or_default();
        for l in children(n).into_iter().flat_map(|c| if c.kind() == "argument_list" { children(c) } else { vec![c] }) {
            if l.kind() == "string" {
                all.push(self.string(l));
            }
            if matches!(l.kind(), "list" | "tuple") {
                all.extend(children(l).into_iter().filter(|s| s.kind() == "string").map(|s| self.string(s)));
            }
        }
        // `__all__ = other.__all__`: nothing to go by.
        m.exports = (!all.is_empty()).then_some(all);
    }

    fn string(&self, n: Node) -> String {
        children(n).into_iter().filter(|c| c.kind() == "string_content").map(|c| self.src(c)).collect()
    }

    fn define(&self, n: Node, into: &mut HashMap<String, Item>) {
        let decorators: Vec<&str> = children(n).into_iter().filter(|c| c.kind() == "decorator").map(|c| self.src(c).trim_start_matches('@').trim()).collect();
        let d = if n.kind() == "decorated_definition" { n.child_by_field_name("definition") } else { Some(n) };
        let Some((d, name)) = d.and_then(|d| Some((d, self.src(d.child_by_field_name("name")?)))) else { return };
        let named = |w: &str| decorators.iter().any(|x| x.split('(').next().unwrap_or(x).rsplit('.').next() == Some(w));
        let gone = decorators.iter().find(|x| x.split('(').next().is_some_and(|h| h.to_lowercase().contains("deprecat")));
        let warns = gone.map(|g| short(g.split_once('(').map_or("", |(_, a)| a.trim_end_matches(')')).trim_matches(['"', '\''])));
        if d.kind() == "class_definition" {
            let mut c = self.class(d);
            c.warns = warns;
            if ["dataclass", "define", "frozen", "attrs", "s"].iter().any(|w| named(w)) {
                c.fields = Some(self.fields(d));
            }
            into.insert(name.into(), Item::Class(c));
            return;
        }
        // The setter of a property.
        if decorators.iter().any(|x| x.ends_with(".setter") || x.ends_with(".deleter")) {
            return;
        }
        let mut f = self.function(d);
        f.warns = warns.or(f.warns);
        f.property = named("property") || named("cached_property");
        f.overloads = named("overload");
        // Code after its overloads: the stub's signatures are what callers see.
        if !f.overloads && matches!(into.get(name), Some(Item::Function(o)) if o.overloads) {
            f.overloads = true;
        }
        into.insert(name.into(), Item::Function(f));
    }

    fn function(&self, d: Node) -> Function {
        let params = d.child_by_field_name("parameters").map(|p| self.params(p)).unwrap_or_default();
        let returns = d.child_by_field_name("return_type").map(|r| self.src(r).trim_matches(['"', '\'']).to_string());
        let is_async = d.child(0).is_some_and(|c| c.kind() == "async");
        Function { params, is_async, returns, warns: d.child_by_field_name("body").and_then(|b| self.warning(b)), ..Default::default() }
    }

    /// The text of a `DeprecationWarning` the body gives.
    fn warning(&self, body: Node) -> Option<String> {
        if !self.src(body).contains("DeprecationWarning") {
            return None;
        }
        let mut stack = vec![body];
        while let Some(n) = stack.pop() {
            if n.kind() == "call" && n.child_by_field_name("function").is_some_and(|f| self.src(f).rsplit('.').next() == Some("warn")) && self.src(n).contains("DeprecationWarning") {
                let args = n.child_by_field_name("arguments").map(children).unwrap_or_default();
                let text = args.iter().find(|a| matches!(a.kind(), "string" | "concatenated_string"));
                return Some(text.map(|t| short(&if t.kind() == "string" { self.string(*t) } else { children(*t).into_iter().map(|s| self.string(s)).collect() })).unwrap_or_default());
            }
            stack.extend(children(n));
        }
        None
    }

    fn params(&self, list: Node) -> Vec<Param> {
        let mut out: Vec<Param> = Vec::new();
        let mut how = How::Any;
        for p in children(list) {
            let name = |n: Option<Node>| n.map(|n| self.src(n).trim_start_matches('*').to_string()).unwrap_or_default();
            let inner = if p.kind() == "typed_parameter" { p.named_child(0) } else { Some(p) };
            let one = match inner.map_or("", |i| i.kind()) {
                "identifier" => Param { name: name(inner), how, default: None },
                "default_parameter" | "typed_default_parameter" => {
                    Param { name: name(p.child_by_field_name("name")), how, default: p.child_by_field_name("value").map(|v| short(self.src(v))) }
                }
                "list_splat_pattern" => {
                    how = How::Name;
                    Param { name: name(inner), how: How::Args, default: None }
                }
                "dictionary_splat_pattern" => Param { name: name(inner), how: How::Kwargs, default: None },
                "keyword_separator" => {
                    how = How::Name;
                    continue;
                }
                "positional_separator" => {
                    out.iter_mut().for_each(|p| p.how = How::Position);
                    continue;
                }
                _ => continue,
            };
            out.push(one);
        }
        out
    }

    fn class(&self, d: Node) -> Class {
        let mut c = Class::default();
        for b in d.child_by_field_name("superclasses").map(children).unwrap_or_default() {
            match b.kind() {
                "identifier" | "attribute" => c.bases.push(self.src(b).into()),
                // `Generic[T]`
                "subscript" => c.bases.extend(b.child_by_field_name("value").map(|v| self.src(v).to_string())),
                "keyword_argument" if self.src(b).contains("ABCMeta") => {}
                "comment" => {}
                _ => c.dynamic = true,
            }
        }
        if let Some(b) = d.child_by_field_name("body") {
            self.members(b, &mut c, NESTED);
        }
        c.dynamic |= c.members.contains_key("__getattr__") || c.members.contains_key("__getattribute__");
        c
    }

    fn members(&self, body: Node, c: &mut Class, deep: usize) {
        for n in children(body) {
            match n.kind() {
                "function_definition" | "decorated_definition" | "class_definition" => {
                    let mut own = HashMap::new();
                    self.define(n, &mut own);
                    let is_static = n.kind() == "decorated_definition" && children(n).iter().any(|d| d.kind() == "decorator" && self.src(*d).contains("staticmethod"));
                    for (name, mut item) in own {
                        if let Item::Function(f) = &mut item {
                            if !is_static && f.params.first().is_some_and(|p| matches!(p.how, How::Any | How::Position)) {
                                f.params.remove(0);
                            }
                            f.overloads |= matches!(c.members.get(&name), Some(Item::Function(o)) if o.overloads);
                        }
                        c.members.insert(name, item);
                    }
                    self.attributes(n, c);
                }
                "expression_statement" => {
                    let left = n.named_child(0).filter(|a| a.kind() == "assignment").and_then(|a| a.child_by_field_name("left"));
                    for t in left.into_iter().flat_map(|l| if l.kind() == "identifier" { vec![l] } else { children(l) }).filter(|t| t.kind() == "identifier") {
                        let same = n.named_child(0).and_then(|a| a.child_by_field_name("right")).filter(|r| r.kind() == "identifier").and_then(|r| c.members.get(self.src(r)).cloned());
                        c.members.entry(self.src(t).into()).or_insert_with(|| same.unwrap_or(Item::Value));
                    }
                }
                "if_statement" | "else_clause" | "elif_clause" | "try_statement" | "except_clause" | "block" if deep > 0 => self.members(n, c, deep - 1),
                _ => {}
            }
        }
    }

    /// `self.x = …` in the methods.
    fn attributes(&self, method: Node, c: &mut Class) {
        let mut stack = vec![method];
        while let Some(n) = stack.pop() {
            if matches!(n.kind(), "assignment" | "augmented_assignment") {
                let left = n.child_by_field_name("left");
                for t in left.into_iter().flat_map(|l| if l.kind() == "attribute" { vec![l] } else { children(l) }).filter(|t| t.kind() == "attribute") {
                    if let (Some(o), Some(a)) = (t.child_by_field_name("object"), t.child_by_field_name("attribute")) {
                        if self.src(o) == "self" {
                            c.members.entry(self.src(a).into()).or_insert(Item::Value);
                        }
                    }
                }
            }
            // `setattr(self, …)` and `self.__dict__.update(…)` make names nobody sees.
            if n.kind() == "call" && (self.src(n).starts_with("setattr(self") || self.src(n).starts_with("self.__dict__.update")) {
                c.dynamic = true;
            }
            stack.extend(children(n));
        }
    }

    /// The annotated names of a dataclass.
    fn fields(&self, d: Node) -> Vec<Param> {
        let mut out = Vec::new();
        for n in d.child_by_field_name("body").map(children).unwrap_or_default() {
            let Some(a) = n.named_child(0).filter(|a| n.kind() == "expression_statement" && a.kind() == "assignment") else { continue };
            let (Some(l), Some(t)) = (a.child_by_field_name("left"), a.child_by_field_name("type")) else { continue };
            let value = a.child_by_field_name("right").map(|v| self.src(v));
            if self.src(t).contains("ClassVar") || value.is_some_and(|v| v.contains("init=False")) {
                continue;
            }
            // `field(repr=False)` gives no default.
            let default = value.filter(|v| !v.contains("field(") || v.contains("default") || v.contains("factory")).map(short);
            out.push(Param { name: self.src(l).into(), how: How::Any, default });
        }
        out
    }
}
