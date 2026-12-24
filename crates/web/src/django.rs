//! Django models read from the source: their fields with those of abstract and concrete
//! bases, what a relation leads to (a class, a `"app.Model"` string, `AUTH_USER_MODEL`), and
//! the reverse relations. What uses them is in `queries`.
//!
//! Nothing is imported or run. Where the source does not say enough (a base class from a
//! package, a decorator), the model is not `complete`, and no name on it is called unknown.

use crate::{scan, ts, Index, Loc};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use tree_sitter::Node;

/// How far bases, imports and variables are followed.
const DEPTH: usize = 12;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Relation {
    #[default]
    None,
    /// `ForeignKey`, `OneToOneField`.
    One,
    Many,
    /// The other side of a `OneToOneField`.
    ReverseOne,
    ReverseMany,
}

#[derive(Clone, Debug)]
pub struct Field {
    /// In queries: `author`, `comment` for the other side of a relation.
    pub name: String,
    /// On an object: the same, but `comment_set`.
    pub accessor: String,
    /// `CharField`; the model for a reverse relation.
    pub kind: String,
    pub at: Option<Loc>,
    /// The model a relation leads to, when it was found.
    pub to: Option<usize>,
    pub relation: Relation,
}

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub name: String,
    /// The app's folder, as in `"shop.Product"`.
    pub app: String,
    pub at: Option<Loc>,
    pub fields: Vec<Field>,
    /// Methods, properties and other names of the class.
    pub attrs: Vec<(String, Loc)>,
    /// Managers by name; whether each is Django's own, which adds no names to a query.
    pub managers: Vec<(String, bool)>,
    /// The class of a manager or query set made for the model.
    manager_classes: Vec<String>,
    pub is_abstract: bool,
    /// Every name of the model is known.
    pub complete: bool,
}

impl Model {
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }
}

pub(crate) type Imports = Vec<(String, String, Option<String>)>;

/// What a file imports.
#[derive(Clone, Debug, Default)]
pub(crate) struct Names {
    pub imports: Imports,
    /// `from .post import *`.
    pub stars: Vec<String>,
}

impl Names {
    pub fn of(root: Node, src: &str) -> Names {
        let mut out = Names::default();
        let mut c = root.walk();
        for st in root.named_children(&mut c) {
            scan::import_names(st, src, &mut out.imports);
            let mut cc = st.walk();
            if st.kind() == "import_from_statement" && st.named_children(&mut cc).any(|k| k.kind() == "wildcard_import") {
                out.stars.extend(st.child_by_field_name("module_name").map(|m| ts::text(m, src).to_string()));
            }
        }
        out
    }
}

#[derive(Clone, Debug, Default)]
pub struct Models {
    pub list: Vec<Model>,
    /// `AUTH_USER_MODEL`, or Django's own `User`.
    pub user: Option<usize>,
    files: HashMap<PathBuf, Names>,
    /// The project adds lookups or fields in ways the source does not show in one place.
    pub open: bool,
}

/// Django's own user, whose fields `AbstractUser` gives too.
const USER: &[(&str, &str)] = &[
    ("password", "CharField"),
    ("last_login", "DateTimeField"),
    ("is_superuser", "BooleanField"),
    ("username", "CharField"),
    ("first_name", "CharField"),
    ("last_name", "CharField"),
    ("email", "EmailField"),
    ("is_staff", "BooleanField"),
    ("is_active", "BooleanField"),
    ("date_joined", "DateTimeField"),
];

#[derive(Clone, Debug)]
enum To {
    Text(String),
    Expr(String),
}

#[derive(Clone, Debug)]
enum Related {
    Default,
    Name(String),
    /// Not a string: the name cannot be told.
    Unclear,
}

#[derive(Clone, Debug)]
struct RawField {
    name: String,
    kind: String,
    at: Loc,
    to: Option<To>,
    related: Related,
    query: Option<String>,
    key: bool,
}

#[derive(Clone, Debug, Default)]
struct Raw {
    name: String,
    file: PathBuf,
    at: Option<Loc>,
    bases: Vec<String>,
    fields: Vec<RawField>,
    attrs: Vec<(String, Loc)>,
    managers: Vec<(String, bool)>,
    manager_classes: Vec<String>,
    is_abstract: bool,
    proxy: bool,
    default_related: Option<String>,
    /// A decorator or a metaclass can add names.
    unclear: bool,
}

#[derive(Clone, Debug)]
enum Base {
    Class(usize),
    /// `django.db.models.Model`, a mixin without fields.
    Model,
    User,
    /// Gives no fields and makes no model: `object`, `ABC`.
    Plain,
    Unknown { model: bool },
}

fn loc(path: &Path, src: &str, n: Node) -> Loc {
    let (line, col) = crate::line_col(src, n.start_byte());
    Loc { path: path.to_path_buf(), line, col }
}

fn is_true(n: Node, src: &str) -> bool {
    ts::text(n, src) == "True"
}

/// `name = value` of a class body, also with a type.
fn assigned<'t>(st: Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    let a = st.named_child(0).filter(|a| st.kind() == "expression_statement" && a.kind() == "assignment")?;
    Some((a.child_by_field_name("left").filter(|l| l.kind() == "identifier")?, a.child_by_field_name("right")?))
}

fn raw_field(name: Node, call: Node, path: &Path, src: &str) -> Option<RawField> {
    let kind = ts::call_name(call, src)?;
    let relation = matches!(kind, "GenericRelation") || kind.ends_with("ForeignKey") && kind != "GenericForeignKey" || kind.ends_with("OneToOneField") || kind.ends_with("ManyToManyField");
    if !relation && !kind.ends_with("Field") && kind != "GenericForeignKey" {
        return None;
    }
    let (args, kw) = ts::args(call);
    let to = relation.then(|| args.first().copied().or_else(|| ts::kwarg(&kw, "to", src))).flatten();
    let to = to.map(|t| ts::string_value(t, src).map_or_else(|| To::Expr(ts::text(t, src).split_whitespace().collect()), To::Text));
    let related = match ts::kwarg(&kw, "related_name", src) {
        None => Related::Default,
        Some(v) => ts::string_value(v, src).map_or(Related::Unclear, Related::Name),
    };
    Some(RawField {
        name: ts::text(name, src).to_string(),
        kind: kind.to_string(),
        at: loc(path, src, name),
        to,
        related,
        query: ts::kwarg(&kw, "related_query_name", src).and_then(|v| ts::string_value(v, src)),
        key: ts::kwarg(&kw, "primary_key", src).is_some_and(|v| is_true(v, src)),
    })
}

fn raw_class(class: Node, decorated: bool, path: &Path, src: &str) -> Option<Raw> {
    let name = class.child_by_field_name("name")?;
    let mut raw = Raw { name: ts::text(name, src).to_string(), file: path.to_path_buf(), at: Some(loc(path, src, name)), unclear: decorated, ..Default::default() };
    if let Some(supers) = class.child_by_field_name("superclasses") {
        let mut c = supers.walk();
        for b in supers.named_children(&mut c) {
            match b.kind() {
                "keyword_argument" => raw.unclear = true,
                "comment" => {}
                // `Base[T]`.
                "subscript" => raw.bases.extend(b.child_by_field_name("value").map(|v| ts::text(v, src).to_string())),
                _ => raw.bases.push(ts::text(b, src).split_whitespace().collect()),
            }
        }
    }
    let body = class.child_by_field_name("body")?;
    let mut c = body.walk();
    for st in body.named_children(&mut c) {
        let inner = if st.kind() == "decorated_definition" { st.child_by_field_name("definition").unwrap_or(st) } else { st };
        match inner.kind() {
            "function_definition" => raw.attrs.extend(inner.child_by_field_name("name").map(|n| (ts::text(n, src).to_string(), loc(path, src, n)))),
            "class_definition" if inner.child_by_field_name("name").is_some_and(|n| ts::text(n, src) == "Meta") => {
                let Some(b) = inner.child_by_field_name("body") else { continue };
                let mut cc = b.walk();
                for (l, r) in b.named_children(&mut cc).filter_map(assigned) {
                    match ts::text(l, src) {
                        "abstract" => raw.is_abstract = is_true(r, src),
                        "proxy" => raw.proxy = is_true(r, src),
                        "default_related_name" => raw.default_related = ts::string_value(r, src),
                        _ => {}
                    }
                }
            }
            "expression_statement" => {
                let Some((l, r)) = assigned(inner) else { continue };
                let name = ts::text(l, src).to_string();
                if r.kind() == "call" {
                    if let Some(f) = raw_field(l, r, path, src) {
                        raw.fields.push(f);
                        continue;
                    }
                    let whole = ts::text(r, src);
                    let made = whole.split(['(', '.']).find(|p| p.ends_with("Manager") || p.ends_with("QuerySet"));
                    if made.is_some() || whole.contains("as_manager") || whole.contains("from_queryset") {
                        raw.managers.push((name, matches!(whole, "models.Manager()" | "Manager()")));
                        raw.manager_classes.extend(whole.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| w.ends_with("Manager") || w.ends_with("QuerySet")).map(str::to_string));
                        continue;
                    }
                }
                raw.attrs.push((name, loc(path, src, l)));
            }
            "if_statement" | "for_statement" | "with_statement" | "try_statement" => raw.unclear = true,
            _ => {}
        }
    }
    Some(raw)
}

/// What the candidate files of a project say, before they are put together.
#[derive(Default)]
pub(crate) struct Builder {
    raws: Vec<Raw>,
    files: HashMap<PathBuf, Names>,
    user_setting: Option<String>,
    open: bool,
}

impl Builder {
    pub fn add(&mut self, path: &Path, src: &str) {
        let Some(tree) = ts::parse(src) else { return };
        let root = tree.root_node();
        self.open |= ["register_lookup", "add_to_class", "contribute_to_class"].iter().any(|w| src.contains(w));
        let mut c = root.walk();
        for st in root.named_children(&mut c) {
            match st.kind() {
                "class_definition" => self.raws.extend(raw_class(st, false, path, src)),
                "decorated_definition" => {
                    let class = st.child_by_field_name("definition").filter(|d| d.kind() == "class_definition");
                    self.raws.extend(class.and_then(|d| raw_class(d, true, path, src)));
                }
                "expression_statement" => {
                    if let Some((_, r)) = assigned(st).filter(|(l, _)| ts::text(*l, src) == "AUTH_USER_MODEL") {
                        self.user_setting = ts::string_value(r, src).or(self.user_setting.take());
                    }
                }
                _ => {}
            }
        }
        self.files.insert(path.to_path_buf(), Names::of(root, src));
    }

    pub fn finish(self, idx: &Index) -> Models {
        let Builder { raws, files, user_setting, open } = self;
        let mut models = Models { files, open, ..Default::default() };
        let mut by_place: HashMap<(&Path, &str), usize> = HashMap::new();
        for (i, r) in raws.iter().enumerate() {
            by_place.insert((&r.file, &r.name), i);
        }
        let mut finder = Finder { idx, files: &models.files, modules: HashMap::new() };
        let mut class_at = |file: &Path, names: &Names, expr: &str| finder.find(file, names, expr, &mut |f, n| by_place.get(&(f, n)).copied());
        let none = Names::default();
        let names_of = |file: &Path| models.files.get(file).unwrap_or(&none);

        let bases: Vec<Vec<Base>> = raws
            .iter()
            .map(|r| {
                let of = |b: &String| match class_at(&r.file, names_of(&r.file), b) {
                    Ok(i) => Base::Class(i),
                    Err(full) => outside(&full, names_of(&r.file).imports.iter().any(|(_, m, _)| m.split('.').next() == Some("django"))),
                };
                r.bases.iter().map(of).collect()
            })
            .collect();
        // The classes that are models, each with every class it takes names from.
        let mut place: HashMap<usize, usize> = HashMap::new();
        let lines: Vec<Line> = (0..raws.len()).map(|i| Line::of(i, &bases, &raws)).collect();
        for (i, l) in lines.iter().enumerate().filter(|(_, l)| l.is_model) {
            place.insert(i, models.list.len());
            let r = &raws[i];
            let mut m = Model {
                name: r.name.clone(),
                app: app_of(&r.file, &idx.root),
                at: r.at.clone(),
                is_abstract: r.is_abstract,
                complete: l.complete && !l.classes.iter().any(|&c| raws[c].unclear),
                ..Default::default()
            };
            for &c in &l.classes {
                let of = &raws[c];
                m.attrs.extend(of.attrs.iter().filter(|a| !m.attrs.iter().any(|b| b.0 == a.0)).cloned().collect::<Vec<_>>());
                m.managers.extend(of.managers.iter().cloned());
                m.manager_classes.extend(of.manager_classes.iter().cloned());
            }
            models.list.push(m);
        }
        let own_user = Model { name: "User".into(), app: "auth".into(), fields: user_fields(), ..Default::default() };
        models.list.push(own_user);
        let django_user = models.list.len() - 1;
        models.user = Some(user_setting.as_deref().and_then(|s| models.by_label(s, "")).unwrap_or(django_user));

        let mut reverse: Vec<(usize, Field)> = Vec::new();
        for (&i, &at) in &place {
            let l = &lines[i];
            let mut fields: Vec<Field> = Vec::new();
            let mut has_key = false;
            for &c in &l.classes {
                for f in &raws[c].fields {
                    if fields.iter().any(|o| o.name == f.name) || raws[i].attrs.iter().any(|a| a.0 == f.name) {
                        continue;
                    }
                    has_key |= f.key;
                    let to = match &f.to {
                        None => None,
                        Some(To::Text(s)) if s == "self" => Some(at),
                        Some(To::Text(s)) => models.by_label(s, &models.list[at].app),
                        Some(To::Expr(e)) if e.ends_with("AUTH_USER_MODEL") || e.starts_with("get_user_model(") => models.user,
                        Some(To::Expr(e)) => match class_at(&raws[c].file, names_of(&raws[c].file), e) {
                            Ok(raw) => place.get(&raw).copied(),
                            Err(full) => (full == "django.contrib.auth.models.User").then_some(django_user),
                        },
                    };
                    let relation = match f.kind.as_str() {
                        k if k.ends_with("ManyToManyField") || k == "GenericRelation" => Relation::Many,
                        _ if f.to.is_some() => Relation::One,
                        _ => Relation::None,
                    };
                    // A concrete base has the other side already.
                    let mine = c == i || raws[c].is_abstract;
                    if let Some(to) = to.filter(|_| mine && !raws[i].is_abstract && !raws[i].proxy && f.kind != "GenericRelation") {
                        reverse.extend(other_side(f, &raws[i], &models.list[at], at, f.kind.ends_with("OneToOneField")).map(|f| (to, f)));
                    }
                    fields.push(Field { name: f.name.clone(), accessor: f.name.clone(), kind: f.kind.clone(), at: Some(f.at.clone()), to, relation });
                }
            }
            if l.user {
                fields.extend(user_fields().into_iter().filter(|f| f.name != "id" && !fields.iter().any(|o| o.name == f.name)).collect::<Vec<_>>());
            }
            if !has_key {
                fields.push(Field { name: "id".into(), accessor: "id".into(), kind: "AutoField".into(), at: None, to: None, relation: Relation::None });
            }
            for parent in l.classes.iter().skip(1).filter(|&&c| lines[c].is_model && !raws[c].is_abstract && !raws[i].proxy) {
                let name = format!("{}_ptr", raws[*parent].name.to_lowercase());
                fields.push(Field { accessor: name.clone(), name, kind: "OneToOneField".into(), at: None, to: place.get(parent).copied(), relation: Relation::One });
            }
            models.list[at].fields = fields;
        }
        reverse.sort_by(|a, b| (a.0, &a.1.name, a.1.to).cmp(&(b.0, &b.1.name, b.1.to)));
        for (to, f) in reverse {
            // The models made of this one have the relation too.
            let heirs = place.iter().filter(|(i, at)| **at == to || lines[**i].classes.iter().skip(1).any(|c| place.get(c) == Some(&to))).map(|(_, at)| *at);
            for h in heirs.chain((to == django_user).then_some(to)).collect::<HashSet<_>>() {
                if f.name.is_empty() {
                    models.list[h].complete = false;
                } else if models.list[h].field(&f.name).is_none() {
                    models.list[h].fields.push(f.clone());
                }
            }
        }
        // Packages have relations to the user that the project's source does not show.
        if let Some(u) = models.user {
            models.list[u].complete = false;
        }
        models
    }
}

fn user_fields() -> Vec<Field> {
    let of = |(name, kind): &(&str, &str)| Field { name: name.to_string(), accessor: name.to_string(), kind: kind.to_string(), at: None, to: None, relation: Relation::None };
    let many = ["groups", "user_permissions"].map(|n| Field { relation: Relation::Many, ..of(&(n, "ManyToManyField")) });
    std::iter::once(of(&("id", "AutoField"))).chain(USER.iter().map(of)).chain(many).collect()
}

/// What the model a relation leads to gets of it, if anything; without a name when it
/// cannot be told.
fn other_side(f: &RawField, raw: &Raw, model: &Model, at: usize, one: bool) -> Option<Field> {
    let lower = model.name.to_lowercase();
    let fill = |s: &str| s.replace("%(class)s", &lower).replace("%(model_name)s", &lower).replace("%(app_label)s", &model.app);
    let given = match &f.related {
        Related::Name(n) => Some(fill(n)),
        Related::Default => raw.default_related.as_deref().map(fill),
        Related::Unclear => Some(String::new()),
    };
    let accessor = given.clone().unwrap_or_else(|| if one { lower.clone() } else { format!("{lower}_set") });
    let name = f.query.as_deref().map(fill).or(given).unwrap_or(lower);
    // `related_name="+"`: there is none.
    (!accessor.ends_with('+')).then(|| Field {
        name,
        accessor,
        kind: model.name.clone(),
        at: Some(f.at.clone()),
        to: Some(at),
        relation: if one { Relation::ReverseOne } else { Relation::ReverseMany },
    })
}

/// The app of a file: the folder of `models.py`, or of the `models` package it is in.
fn app_of(file: &Path, root: &Path) -> String {
    let dirs: Vec<String> = file.parent().and_then(|d| d.strip_prefix(root).ok()).into_iter().flat_map(|d| d.iter()).map(|p| p.to_string_lossy().into_owned()).collect();
    let at = dirs.iter().rposition(|d| d == "models").unwrap_or(dirs.len());
    at.checked_sub(1).map(|i| dirs[i].clone()).unwrap_or_default()
}

/// A base class that is not in the project, by its full name. `django`: the file imports it,
/// so a package's `SomethingModel` is one of Django's and not Pydantic's.
fn outside(full: &str, django: bool) -> Base {
    match full {
        "django.db.models.Model" | "django.contrib.gis.db.models.Model" => Base::Model,
        "django.contrib.auth.models.AbstractUser" => Base::User,
        "object" | "abc.ABC" | "typing.Generic" | "typing.Protocol" => Base::Plain,
        _ => Base::Unknown { model: full.starts_with("django.contrib.") && full.contains(".models.") || django && full.ends_with("Model") },
    }
}

/// A class with those it takes names from, nearest first.
#[derive(Default)]
struct Line {
    classes: Vec<usize>,
    is_model: bool,
    user: bool,
    complete: bool,
}

impl Line {
    fn of(i: usize, bases: &[Vec<Base>], raws: &[Raw]) -> Line {
        let mut out = Line { complete: true, ..Default::default() };
        let mut queue = vec![i];
        while let Some(c) = queue.pop() {
            if out.classes.contains(&c) || out.classes.len() > 50 {
                continue;
            }
            out.classes.push(c);
            for b in bases[c].iter().rev() {
                match b {
                    Base::Class(k) => queue.push(*k),
                    Base::Model => out.is_model = true,
                    Base::User => (out.is_model, out.user) = (true, true),
                    Base::Plain => {}
                    Base::Unknown { model } => {
                        out.complete = false;
                        out.is_model |= *model && !raws[c].fields.is_empty();
                    }
                }
            }
        }
        out
    }
}

/// Finds the class an expression names in a file, through imports and packages.
pub(crate) struct Finder<'a> {
    idx: &'a Index,
    files: &'a HashMap<PathBuf, Names>,
    /// Modules already looked for: the same ones come again and again.
    modules: HashMap<(PathBuf, String), Option<PathBuf>>,
}

impl Finder<'_> {
    fn module(&mut self, from: &Path, module: &str) -> Option<PathBuf> {
        let near = if module.starts_with('.') { from.parent().unwrap_or(from).to_path_buf() } else { PathBuf::new() };
        self.modules.entry((near, module.to_string())).or_insert_with(|| scan::resolve_module(self.idx, from, module)).clone()
    }

    /// The class, or its full name when it is not in the project.
    fn find(&mut self, file: &Path, names: &Names, expr: &str, at: &mut dyn FnMut(&Path, &str) -> Option<usize>) -> Result<usize, String> {
        let (mut file, mut names, mut expr) = (file.to_path_buf(), names.clone(), expr.to_string());
        for _ in 0..DEPTH {
            if let Some(i) = at(&file, &expr) {
                return Ok(i);
            }
            let (first, rest) = expr.split_once('.').map_or((expr.as_str(), None), |(a, b)| (a, Some(b)));
            // `import shop.models` is written out; the longest import counts.
            let long = names.imports.iter().filter(|(b, _, n)| n.is_none() && b.contains('.') && expr.strip_prefix(b.as_str()).is_some_and(|r| r.starts_with('.'))).max_by_key(|i| i.0.len());
            let (module, inside): (String, String) = match long {
                Some((b, m, _)) => (m.clone(), expr[b.len() + 1..].to_string()),
                None => match names.imports.iter().rev().find(|(b, _, _)| b == first) {
                    Some((_, m, Some(name))) => {
                        let full = if m.ends_with('.') { format!("{m}{name}") } else { format!("{m}.{name}") };
                        match rest {
                            // `from shop import models`, then `models.Product`.
                            Some(r) if self.module(&file, &full).is_some() || m.starts_with("django") => (full, r.to_string()),
                            _ => (m.clone(), rest.map_or(name.clone(), |r| format!("{name}.{r}"))),
                        }
                    }
                    Some((_, m, None)) => (m.clone(), rest.unwrap_or_default().to_string()),
                    None => {
                        for star in &names.stars {
                            let Some(f) = self.module(&file, star) else { continue };
                            if let Some(i) = at(&f, &expr) {
                                return Ok(i);
                            }
                        }
                        return Err(expr);
                    }
                },
            };
            let Some(next) = self.module(&file, &module) else { return Err(format!("{module}.{inside}")) };
            if next == file {
                return Err(expr);
            }
            names = self.files.get(&next).cloned().unwrap_or_default();
            (file, expr) = (next, inside);
        }
        Err(expr)
    }
}

impl Models {
    pub fn is_empty(&self) -> bool {
        self.list.iter().all(|m| m.at.is_none())
    }

    /// Whether a model called `class` has `name` only when Django runs: no class says it in the
    /// source. `Self` is any of them.
    pub fn made_by_django(&self, class: &str, name: &str) -> bool {
        self.list.iter().filter(|m| class == "Self" || m.name == class).any(|m| match name {
            "objects" => m.managers.is_empty() || m.managers.iter().any(|x| x.0 == "objects"),
            "id" => m.field("id").is_some(),
            "pk" | "_meta" | "_default_manager" | "_base_manager" | "DoesNotExist" | "MultipleObjectsReturned" => true,
            _ => {
                let choice = name.strip_prefix("get_").and_then(|n| n.strip_suffix("_display"));
                let date = name.strip_prefix("get_next_by_").or_else(|| name.strip_prefix("get_previous_by_"));
                let key = name.strip_suffix("_id").and_then(|n| m.field(n)).is_some_and(|f| f.relation == Relation::One);
                key || choice.or(date).is_some_and(|n| m.field(n).is_some()) || m.fields.iter().any(|f| f.at.is_none() && f.accessor == name || f.accessor == name && matches!(f.relation, Relation::ReverseOne | Relation::ReverseMany))
            }
        })
    }

    /// Whether `class` is that of a field of some model: `CharField`, `ForeignKey`.
    pub fn is_field_class(&self, class: &str) -> bool {
        self.list.iter().flat_map(|m| &m.fields).any(|f| f.kind == class && !matches!(f.relation, Relation::ReverseOne | Relation::ReverseMany))
    }

    /// `"shop.Product"`, or `"Product"` in the app `near`.
    fn by_label(&self, label: &str, near: &str) -> Option<usize> {
        let (app, name) = label.rsplit_once('.').unwrap_or((near, label));
        let named: Vec<usize> = (0..self.list.len()).filter(|&i| self.list[i].name == name).collect();
        named.iter().copied().find(|&i| self.list[i].app == app).or_else(|| (named.len() == 1).then(|| named[0]))
    }

    /// The model `expr` names in a file with `names`.
    pub(crate) fn named(&self, idx: &Index, file: &Path, names: &Names, expr: &str) -> Option<usize> {
        if expr.starts_with("get_user_model(") {
            return self.user;
        }
        let mut at = |f: &Path, n: &str| self.list.iter().position(|m| m.name == n && m.at.as_ref().is_some_and(|a| a.path == f));
        let mut finder = Finder { idx, files: &self.files, modules: HashMap::new() };
        match finder.find(file, names, expr, &mut at) {
            Ok(i) => Some(i),
            Err(full) => (full == "django.contrib.auth.models.User").then(|| self.list.iter().rposition(|m| m.at.is_none())).flatten(),
        }
    }

    /// The only model whose managers are made of the class `name`.
    pub(crate) fn of_manager(&self, name: &str) -> Option<usize> {
        let mut found = (0..self.list.len()).filter(|&i| self.list[i].manager_classes.iter().any(|c| c == name) && !self.list[i].is_abstract);
        found.next().filter(|_| found.next().is_none())
    }
}
