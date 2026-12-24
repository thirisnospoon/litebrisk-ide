//! Everything an entity needs besides its model: schemas, routes, tests and a migration, put
//! where the project keeps such files. Nothing is written here: a plan has each file as it is
//! and as it would be.

mod alembic;
mod django;
mod edit;
mod fastapi;

use crate::classes::{Assign, PyFile, Sources};
use crate::models::{call, Field, Kind, Model, Type};
use crate::scan::{resolve_module, MAX_PY};
use crate::Index;
use i18n::{tr, trf};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Files read to learn how the project is laid out.
const MAX_FILES: usize = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Schemas,
    Routes,
    /// Where the routes are added to the application.
    Application,
    Tests,
    Migration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePlan {
    pub part: Part,
    pub path: PathBuf,
    /// None: the file is new.
    pub before: Option<String>,
    pub after: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub files: Vec<FilePlan>,
    /// What the user has to know or do.
    pub notes: Vec<String>,
    /// The Django app whose migration its own `makemigrations` has to write.
    pub django_app: Option<String>,
}

impl Index {
    /// The plan for the class `name` of the file `path`. It reads the project's Python files.
    pub fn entity(&self, path: &Path, name: &str) -> Result<Plan, String> {
        let mut p = Project::read(self);
        let file = p.sources.file(path).ok_or_else(|| trf("Cannot read {file}", &[("file", &path.display().to_string())]))?;
        let found = p.sources.class(&file, name).ok_or_else(|| trf("{name} is not in the file", &[("name", name)]))?;
        let model = crate::models::model(&found, &mut p.sources).filter(|m| m.kind.is_table());
        let model = model.ok_or_else(|| trf("{name} is not a model of Django, SQLAlchemy or SQLModel", &[("name", name)]))?;
        let family = p.sources.family(&found).0;
        let mut written: Vec<Assign> = Vec::new();
        for f in family.iter().rev() {
            for a in &f.class().assigns {
                written.retain(|w| w.name != a.name);
                written.push(a.clone());
            }
        }
        let e = Entity::new(model, written, found.file.clone())?;
        if e.model.kind == Kind::Django {
            django::plan(&mut p, &e)
        } else {
            fastapi::plan(&mut p, &e)
        }
    }
}

/// The project's Python files as text.
struct Project<'a> {
    idx: &'a Index,
    sources: Sources<'a>,
    files: Vec<Rc<PyFile>>,
}

impl<'a> Project<'a> {
    fn read(idx: &'a Index) -> Project<'a> {
        let mut sources = Sources::new(idx);
        let small = |p: &&PathBuf| std::fs::metadata(p).is_ok_and(|m| m.len() <= MAX_PY);
        let files = idx.py_files.iter().filter(small).take(MAX_FILES).filter_map(|p| sources.file(p)).collect();
        Project { idx, sources, files }
    }

    /// The folder modules are named from: the one most imports agree on.
    fn base(&self) -> PathBuf {
        let mut votes: BTreeMap<PathBuf, usize> = BTreeMap::new();
        let mut asked = 0;
        for f in &self.files {
            for (_, module, _) in f.imports.iter().filter(|(_, m, _)| m.contains('.') && !m.starts_with('.')) {
                if asked > 400 {
                    break;
                }
                asked += 1;
                let Some(target) = resolve_module(self.idx, &f.path, module) else { continue };
                let up = module.split('.').count() + usize::from(target.ends_with("__init__.py"));
                if let Some(base) = target.ancestors().nth(up) {
                    *votes.entry(base.to_path_buf()).or_default() += 1;
                }
            }
        }
        votes.into_iter().filter(|(b, _)| b.starts_with(&self.idx.root)).max_by_key(|(_, n)| *n).map(|(b, _)| b).unwrap_or_else(|| {
            let src = self.idx.root.join("src");
            let in_src = !src.join("__init__.py").exists() && self.files.iter().any(|f| f.path.starts_with(&src));
            if in_src { src } else { self.idx.root.clone() }
        })
    }

    /// `app.models.item` for `app/models/item.py`.
    fn module(&self, base: &Path, path: &Path) -> String {
        let rel = path.strip_prefix(base).unwrap_or(path).with_extension("");
        let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).filter(|c| c != "__init__").collect();
        parts.join(".")
    }

    /// The module as a file in `from`'s folder names it: from the package, when the files there
    /// do so.
    fn import_path(&self, base: &Path, from: &Path, target: &Path) -> String {
        let dir = from.parent().unwrap_or(from);
        let near = |f: &&Rc<PyFile>| f.path.parent() == Some(dir);
        let own = |m: &str| m.starts_with('.') || resolve_module(self.idx, from, m).is_some();
        let (mut dots, mut names) = (0, 0);
        for (_, m, _) in self.files.iter().filter(near).flat_map(|f| f.imports.iter()).filter(|(_, m, _)| own(m)) {
            if m.starts_with('.') {
                dots += 1;
            } else {
                names += 1;
            }
        }
        // In an empty folder: as in the whole project.
        if dots + names == 0 {
            dots = self.files.iter().flat_map(|f| f.imports.iter()).filter(|(_, m, _)| m.starts_with('.')).count();
            names = self.files.iter().flat_map(|f| f.imports.iter()).filter(|(_, m, _)| !m.starts_with('.') && resolve_module(self.idx, from, m).is_some()).take(dots + 1).count();
        }
        let whole = self.module(base, target);
        let package = self.module(base, &dir.join("__init__.py"));
        if dots <= names || package.is_empty() || whole.split('.').next() != package.split('.').next() {
            return whole;
        }
        let (a, b): (Vec<&str>, Vec<&str>) = (package.split('.').collect(), whole.split('.').collect());
        let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
        format!("{}{}", ".".repeat(a.len() - same + 1), b[same..].join("."))
    }

    fn text(&self, path: &Path) -> Option<String> {
        self.files.iter().find(|f| f.path == path).map(|f| f.src.clone())
    }

    /// The nearest file to `to` of those that pass.
    fn nearest(&self, to: &Path, pass: impl Fn(&PyFile) -> bool) -> Option<Rc<PyFile>> {
        let shared = |p: &Path| p.components().zip(to.components()).take_while(|(a, b)| a == b).count();
        self.files.iter().filter(|f| pass(f)).max_by_key(|f| (shared(&f.path), std::cmp::Reverse(f.path.components().count()))).cloned()
    }

    fn is_test(&self, path: &Path) -> bool {
        let rel = path.strip_prefix(&self.idx.root).unwrap_or(path);
        let named = rel.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("test") || n.ends_with("_test.py") || n == "conftest.py");
        named || rel.components().any(|c| c.as_os_str() == "tests" || c.as_os_str() == "test")
    }

    /// Adds a file to the plan; a second change of it goes on from the first.
    fn change(&self, plan: &mut Plan, part: Part, path: &Path, make: impl FnOnce(&str) -> String) {
        if let Some(f) = plan.files.iter_mut().find(|f| f.path == path) {
            f.after = make(&f.after);
            return;
        }
        // A file that cannot be read as Python text is not one to replace.
        let before = self.text(path).or_else(|| std::fs::read_to_string(path).ok()).map(|t| t.replace("\r\n", "\n"));
        if before.is_none() && path.exists() {
            plan.notes.push(trf("Cannot read {file}: it stays as it is", &[("file", &path.display().to_string())]));
            return;
        }
        let after = make(before.as_deref().unwrap_or(""));
        if before.as_deref() != Some(&after) {
            plan.files.push(FilePlan { part, path: path.into(), before, after });
        }
    }
}

/// The model with the names its files use.
struct Entity {
    model: Model,
    written: Vec<Assign>,
    file: Rc<PyFile>,
    /// `order_item`, `order_items`.
    one: String,
    many: String,
    primary: Field,
}

impl Entity {
    fn new(model: Model, written: Vec<Assign>, file: Rc<PyFile>) -> Result<Entity, String> {
        let keys: Vec<&Field> = model.fields.iter().filter(|f| f.primary).collect();
        let [primary] = keys.as_slice() else {
            return Err(trf("{name} needs one primary key", &[("name", &model.name)]));
        };
        let primary = (*primary).clone();
        let one = snake(&model.name);
        let many = plural(&one);
        Ok(Entity { model, written, file, one, many, primary })
    }

    fn name(&self) -> &str {
        &self.model.name
    }

    fn value(&self, field: &str) -> Option<&str> {
        self.written.iter().find(|a| a.name == field)?.value.as_deref()
    }

    /// The enumeration a field's values come from, as the model's file names it.
    fn choice_class(&self, field: &str) -> Option<String> {
        let a = self.written.iter().find(|a| a.name == field)?;
        let name = |t: &str| {
            let t = t.trim();
            (!t.is_empty() && t.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')).then(|| t.to_string())
        };
        let from_type = a.annotation.as_deref().map(|t| {
            let t = t.strip_prefix("Mapped[").and_then(|t| t.strip_suffix(']')).unwrap_or(t);
            let t = t.strip_prefix("Optional[").and_then(|t| t.strip_suffix(']')).unwrap_or(t);
            t.split('|').next().unwrap_or(t).to_string()
        });
        from_type.as_deref().and_then(name).or_else(|| {
            let (_, args) = call(a.value.as_deref()?)?;
            args.0.iter().filter_map(|t| call(t)).find(|(n, _)| n.ends_with("Enum")).and_then(|(_, a)| name(a.0.first()?))
        })
    }

    /// The fields who makes one gives.
    fn given(&self) -> impl Iterator<Item = &Field> {
        self.model.fields.iter().filter(|f| !f.made)
    }

    /// The field a test changes, with its value before and after.
    fn probe(&self) -> Option<(&Field, Value, Value)> {
        let short = |s: &str, n: Option<u32>| -> String { s.chars().take(n.unwrap_or(u32::MAX) as usize).collect() };
        self.given().filter(|f| !f.primary && f.foreign.is_none() && !is_secret(&f.name)).find_map(|f| {
            let (a, b): (Value, Value) = match f.ty {
                Type::Str if f.max_length != Some(0) => (short("string", f.max_length).into(), short("changed", f.max_length).into()),
                Type::Int => (1.into(), 2.into()),
                Type::Bool => (true.into(), false.into()),
                Type::Email => ("user@example.com".into(), "new@example.com".into()),
                _ => return None,
            };
            // A default would be the example instead.
            Some((f, a, b))
        })
    }

    /// The body that makes one.
    fn example(&self, sources: &mut Sources) -> Value {
        let mut v = crate::example::object(&self.model, &self.file, sources, 0);
        if let (Some(m), Some((f, a, _))) = (v.as_object_mut(), self.probe()) {
            m.insert(f.name.clone(), a);
        }
        v
    }
}

/// It must not be in what the API answers.
fn is_secret(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["password", "passwd", "secret", "token", "api_key", "private_key"].iter().any(|w| n.contains(w))
}

/// `OrderItem` → `order_item`, `HTTPRoute` → `http_route`.
fn snake(name: &str) -> String {
    let c: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, ch) in c.iter().enumerate() {
        let edge = i > 0 && ch.is_uppercase() && (!c[i - 1].is_uppercase() || c.get(i + 1).is_some_and(|n| n.is_lowercase()));
        if edge && !out.ends_with('_') {
            out.push('_');
        }
        out.extend(ch.to_lowercase());
    }
    out
}

fn plural(one: &str) -> String {
    let vowel = |c: Option<char>| c.is_some_and(|c| "aeiou".contains(c));
    let mut back = one.chars().rev();
    match (back.next(), back.next()) {
        (Some('y'), b) if !vowel(b) => format!("{}ies", &one[..one.len() - 1]),
        (Some('o'), b) if !vowel(b) && ["hero", "potato", "tomato", "echo", "veto"].iter().any(|w| one.ends_with(w)) => format!("{one}es"),
        (Some('s' | 'x' | 'z'), _) | (Some('h'), Some('c' | 's')) => format!("{one}es"),
        _ => format!("{one}s"),
    }
}

/// A JSON value as Python.
fn python(v: &Value, pad: usize) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Array(a) => format!("[{}]", a.iter().map(|v| python(v, pad)).collect::<Vec<_>>().join(", ")),
        Value::Object(m) if m.is_empty() => "{}".into(),
        Value::Object(m) => {
            let inner = " ".repeat(pad + 4);
            let rows: String = m.iter().map(|(k, v)| format!("{inner}{}: {},\n", Value::from(k.as_str()), python(v, pad + 4))).collect();
            format!("{{\n{rows}{}}}", " ".repeat(pad))
        }
        v => v.to_string(),
    }
}

fn open_to_all() -> String {
    tr("The new routes check no permissions: add the checks your other routes have").into()
}

#[cfg(test)]
mod tests;
