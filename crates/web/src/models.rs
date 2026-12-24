//! Data classes of the project read from the source: Pydantic models, SQLModel and SQLAlchemy
//! tables, Django models and the serializers of Django REST Framework.

use crate::classes::{Class, Found, PyFile, Sources};
use crate::{ts, Index, Loc};
use std::path::Path;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pydantic,
    /// `table`: it is a table, not only a shape of data.
    SqlModel { table: bool },
    SqlAlchemy,
    Django,
    Serializer,
}

impl Kind {
    /// It has a table in the database.
    pub fn is_table(self) -> bool {
        matches!(self, Kind::SqlModel { table: true } | Kind::SqlAlchemy | Kind::Django)
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Pydantic => "Pydantic",
            Kind::SqlModel { .. } => "SQLModel",
            Kind::SqlAlchemy => "SQLAlchemy",
            Kind::Django => "Django",
            Kind::Serializer => "Django REST Framework",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Int,
    Float,
    Decimal,
    Bool,
    Str,
    Date,
    DateTime,
    Time,
    Duration,
    Uuid,
    Email,
    Url,
    Bytes,
    Json,
    /// The Python values, as written.
    Choice(Vec<String>),
    List(Box<Type>),
    Dict(Box<Type>),
    /// Another class of the project, as named in the file.
    Class(String),
    /// Not known here, as written.
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub ty: Type,
    /// It may be None.
    pub optional: bool,
    /// Its default as written, when it is a plain value.
    pub default: Option<String>,
    /// It need not be given: there is a default, plain or not.
    pub has_default: bool,
    pub primary: bool,
    /// Set by the database or the framework, not by who makes the object.
    pub made: bool,
    pub max_length: Option<u32>,
    /// A value it takes where the usual one of its type may not do, as written: the first of
    /// its own `examples`.
    pub example: Option<String>,
    /// `users.id`, or the class for Django.
    pub foreign: Option<String>,
    pub unique: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub name: String,
    pub kind: Kind,
    /// Where its name is.
    pub at: Loc,
    pub table: Option<String>,
    pub fields: Vec<Field>,
}

impl Index {
    /// The models of a Python file whose text is `src`, in order.
    pub fn models_in(&self, path: &Path, src: &str) -> Vec<Model> {
        let mut sources = Sources::new(self);
        sources.put(path, src.to_string());
        let Some(file) = sources.file(path) else { return Vec::new() };
        let mut out = Vec::new();
        for c in &file.classes {
            let found = sources.class(&file, &c.name);
            out.extend(found.and_then(|f| model(&f, &mut sources)));
        }
        out
    }
}

/// Names of a type without its module: `sa.String` → `String`.
fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name).trim()
}

fn kind_of(family: &[Found], outside: &[String]) -> Option<Kind> {
    let from = |names: &[&str]| outside.iter().any(|b| names.contains(&b.as_str()));
    let imports = |module: &str| family.iter().any(|f| f.file.imports.iter().any(|(_, m, _)| m == module || m.starts_with(&format!("{module}."))));
    let c = family[0].class();
    if from(&["SQLModel"]) {
        return Some(Kind::SqlModel { table: c.keywords.iter().any(|(k, v)| k == "table" && v == "True") });
    }
    if outside.iter().any(|b| b.ends_with("Serializer")) && imports("rest_framework") {
        return Some(Kind::Serializer);
    }
    if from(&["BaseModel", "RootModel", "GenericModel"]) && imports("pydantic") {
        return Some(Kind::Pydantic);
    }
    let column = |c: &Class| c.assigns.iter().any(|a| a.value.as_deref().is_some_and(|v| matches!(last(v.split('(').next().unwrap_or("")), "Column" | "mapped_column")) || a.annotation.as_deref().is_some_and(|t| t.starts_with("Mapped[")));
    if c.assigns.iter().any(|a| a.name == "__tablename__") || column(c) {
        return Some(Kind::SqlAlchemy);
    }
    (from(&["Model"]) && imports("django.db")).then_some(Kind::Django)
}

pub(crate) fn model(found: &Found, sources: &mut Sources) -> Option<Model> {
    let (family, outside) = sources.family(found);
    let kind = kind_of(&family, &outside)?;
    let c = found.class();
    let mut fields: Vec<Field> = Vec::new();
    // The bases' fields come first, and a class redefines them in place.
    for f in family.iter().rev() {
        for a in &f.class().assigns {
            if a.name.starts_with("__") || matches!(a.name.as_str(), "model_config" | "objects") {
                continue;
            }
            let Some(field) = field(kind, &a.name, a.annotation.as_deref(), a.value.as_deref(), &f.file, sources) else { continue };
            match fields.iter_mut().find(|x| x.name == field.name) {
                Some(old) => *old = field,
                None => fields.push(field),
            }
        }
    }
    if kind == Kind::Django {
        if !fields.iter().any(|f| f.primary) {
            fields.insert(0, Field { primary: true, made: true, has_default: true, ..plain("id", Type::Int) });
        }
    } else if kind == Kind::Serializer {
        let model_of = meta_of(&family, "model").and_then(|(file, m)| sources.class(&file, &m)).and_then(|m| model(&m, sources));
        if let Some(m) = model_of {
            let list = |name: &str| meta_of(&family, name).and_then(|(_, v)| ts::expression(&v, ts::string_list)).unwrap_or_default();
            // `fields = "__all__"` has no names in it.
            let (names, exclude) = (list("fields"), list("exclude"));
            let mut read_only = list("read_only_fields");
            read_only.extend(meta_of(&family, "extra_kwargs").map(|(_, v)| read_only_in(&v)).unwrap_or_default());
            let mut all: Vec<Field> = m.fields.into_iter().filter(|f| (names.is_empty() || names.contains(&f.name)) && !exclude.contains(&f.name)).collect();
            for f in &mut all {
                f.made |= read_only.contains(&f.name);
            }
            for f in fields {
                match all.iter_mut().find(|x| x.name == f.name) {
                    Some(old) => *old = f,
                    None => all.push(f),
                }
            }
            fields = all;
        }
    }
    let table = match kind {
        Kind::Django => c.meta("db_table"),
        _ => c.value("__tablename__"),
    };
    Some(Model { name: c.name.clone(), kind, at: found.file.loc(c.at), table: table.and_then(ts::literal_string), fields })
}

/// A value of a serializer's `Meta` with the file it is in: the nearest `Meta` hides the
/// others unless it is made from one.
fn meta_of(family: &[Found], name: &str) -> Option<(Rc<PyFile>, String)> {
    for f in family {
        let c = f.class();
        let Some(bases) = &c.meta_bases else { continue };
        if let Some(v) = c.meta(name) {
            return Some((f.file.clone(), v.to_string()));
        }
        if bases.is_empty() {
            return None;
        }
    }
    None
}

/// The fields `extra_kwargs = {"count": {"read_only": True}}` makes read-only.
fn read_only_in(extra: &str) -> Vec<String> {
    ts::expression(extra, |dict, s| {
        let mut c = dict.walk();
        let pairs = dict.named_children(&mut c).filter_map(|p| Some((p.child_by_field_name("key")?, p.child_by_field_name("value")?)));
        let read_only = pairs.filter(|(_, v)| {
            let mut c = v.walk();
            let found = v.named_children(&mut c).any(|p| {
                let of = |k: &str| p.child_by_field_name(k);
                of("key").and_then(|k| ts::string_value(k, s)).as_deref() == Some("read_only") && of("value").is_some_and(|v| v.kind() == "true")
            });
            found
        });
        read_only.filter_map(|(k, _)| ts::string_value(k, s)).collect()
    })
    .unwrap_or_default()
}

fn plain(name: &str, ty: Type) -> Field {
    Field { name: name.into(), ty, optional: false, default: None, has_default: false, primary: false, made: false, max_length: None, example: None, foreign: None, unique: false }
}

/// The arguments of a call written as text: positional and named ones, as text.
pub(crate) type Args = (Vec<String>, Vec<(String, String)>);

/// The name and the arguments of `value` when it is a call.
pub(crate) fn call(value: &str) -> Option<(String, Args)> {
    ts::expression(value, |n, s| {
        let name = ts::call_name(n, s).filter(|_| n.kind() == "call")?.to_string();
        let (pos, kw) = ts::args(n);
        let text = |n: tree_sitter::Node| ts::text(n, s).to_string();
        Some((name, (pos.into_iter().map(text).collect(), kw.into_iter().map(|(k, v)| (text(k), text(v))).collect())))
    })
    .flatten()
}

pub(crate) fn arg<'a>(args: &'a Args, name: &str) -> Option<&'a str> {
    args.1.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// A value that means the same anywhere: a number, a string, True, False, None.
fn is_plain(v: &str) -> bool {
    ts::expression(v, |n, s| match n.kind() {
        "integer" | "float" | "true" | "false" | "none" => true,
        "unary_operator" => ts::text(n, s).trim_start_matches(['-', '+']).starts_with(|c: char| c.is_ascii_digit()),
        "string" => ts::string_value(n, s).is_some(),
        _ => false,
    })
    .unwrap_or(false)
}

fn set_default(f: &mut Field, v: &str) {
    if v == "..." {
        return;
    }
    f.has_default = true;
    f.default = is_plain(v).then(|| v.to_string());
}

fn field(kind: Kind, name: &str, annotation: Option<&str>, value: Option<&str>, file: &Rc<PyFile>, sources: &mut Sources) -> Option<Field> {
    match kind {
        Kind::Django => django_field(name, &call(value?)?, file, sources),
        Kind::Serializer => serializer_field(name, &call(value?)?, file, sources),
        Kind::SqlAlchemy => column(name, annotation, value, file, sources),
        Kind::Pydantic | Kind::SqlModel { .. } => {
            let annotation = annotation.filter(|a| !a.trim_matches('"').starts_with("ClassVar"))?;
            let (ty, optional) = type_of(annotation, file, sources);
            let mut f = Field { optional, ..plain(name, ty) };
            let inside = annotation.contains("Annotated").then(|| parts(annotation)).into_iter().flatten().skip(1).filter_map(|p| call(&p));
            let own = value.and_then(call);
            if own.as_ref().is_some_and(|(n, _)| n == "Relationship") {
                return None;
            }
            match (value, &own) {
                (Some(_), Some((n, args))) if n == "Field" => {
                    if let Some(d) = args.0.first().map(String::as_str).or_else(|| arg(args, "default")) {
                        set_default(&mut f, d);
                    }
                    f.has_default |= arg(args, "default_factory").is_some();
                }
                (Some(v), _) => set_default(&mut f, v),
                (None, _) => {}
            }
            for (_, args) in inside.chain(own).filter(|(n, _)| n == "Field") {
                f.primary |= arg(&args, "primary_key") == Some("True");
                f.unique |= arg(&args, "unique") == Some("True");
                f.foreign = f.foreign.or_else(|| arg(&args, "foreign_key").and_then(ts::literal_string));
                f.max_length = f.max_length.or_else(|| arg(&args, "max_length").and_then(|n| n.parse().ok()));
                f.example = f.example.or_else(|| arg(&args, "examples").and_then(first_item));
            }
            f.made = f.primary && f.ty == Type::Int && f.has_default;
            Some(f)
        }
    }
}

/// The first item of a list written as text.
fn first_item(list: &str) -> Option<String> {
    ts::expression(list, |n, s| n.named_child(0).filter(|_| n.kind() == "list").map(|i| ts::text(i, s).to_string())).flatten()
}

/// What stands between the outermost brackets, split at its commas: `Annotated[int, Path()]` →
/// `int`, `Path()`.
pub(crate) fn parts(t: &str) -> Vec<String> {
    let (Some(a), Some(b)) = (t.find('['), t.rfind(']')) else { return Vec::new() };
    if a >= b {
        return Vec::new();
    }
    split(&t[a + 1..b], ',')
}

/// Split at a character that is not inside brackets or quotes.
fn split(t: &str, at: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut depth = 0;
    let mut quote = None;
    for c in t.chars() {
        match (quote, c) {
            (Some(q), _) if q == c => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '[' | '(' | '{') => depth += 1,
            (None, ']' | ')' | '}') => depth -= 1,
            (None, _) if c == at && depth == 0 => {
                out.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(l) = out.last_mut() {
            l.push(c);
        }
    }
    out.into_iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

/// The type an annotation names, and whether it may be None.
pub(crate) fn type_of(annotation: &str, file: &Rc<PyFile>, sources: &mut Sources) -> (Type, bool) {
    read_type(annotation, file, sources, 0)
}

fn read_type(t: &str, file: &Rc<PyFile>, sources: &mut Sources, depth: usize) -> (Type, bool) {
    let t = t.trim();
    // `"Item"`: a class that is defined later.
    let t = t.strip_prefix(['"', '\'']).and_then(|r| r.strip_suffix(['"', '\''])).filter(|r| !r.contains(['"', '\''])).unwrap_or(t).trim();
    let other = |t: &str| (Type::Other(t.to_string()), false);
    if depth > 8 {
        return other(t);
    }
    let choices = split(t, '|');
    let union = if choices.len() > 1 { Some(choices) } else { None };
    let head = last(t.split('[').next().unwrap_or(t)).to_string();
    let union = union.or_else(|| (head == "Union" && t.contains('[')).then(|| parts(t)));
    if let Some(all) = union {
        let some: Vec<&String> = all.iter().filter(|c| *c != "None").collect();
        let null = some.len() < all.len();
        return match some.first() {
            Some(first) => {
                let (ty, n) = read_type(first, file, sources, depth + 1);
                (ty, n || null)
            }
            None => other(t),
        };
    }
    if t.contains('[') {
        let inner = parts(t);
        let mut of = |i: usize| inner.get(i).map(|p| read_type(p, file, sources, depth + 1).0).unwrap_or_else(|| Type::Other("Any".into()));
        return match head.as_str() {
            "Optional" => (of(0), true),
            "Annotated" | "Mapped" | "Final" | "Required" | "NotRequired" => match inner.first() {
                Some(p) => read_type(p, file, sources, depth + 1),
                None => other(t),
            },
            "list" | "List" | "Sequence" | "Iterable" | "set" | "Set" | "frozenset" | "tuple" | "Tuple" | "conlist" => (Type::List(Box::new(of(0))), false),
            "dict" | "Dict" | "Mapping" => (Type::Dict(Box::new(of(1))), false),
            "Literal" => (Type::Choice(inner), false),
            _ => other(t),
        };
    }
    let ty = match head.as_str() {
        "int" | "PositiveInt" | "NonNegativeInt" | "StrictInt" => Type::Int,
        "float" | "PositiveFloat" | "NonNegativeFloat" | "StrictFloat" => Type::Float,
        "Decimal" => Type::Decimal,
        "bool" | "StrictBool" => Type::Bool,
        "str" | "StrictStr" | "SecretStr" => Type::Str,
        "date" => Type::Date,
        "datetime" | "AwareDatetime" | "NaiveDatetime" => Type::DateTime,
        "time" => Type::Time,
        "timedelta" => Type::Duration,
        "UUID" | "UUID1" | "UUID4" | "UUID7" => Type::Uuid,
        "EmailStr" => Type::Email,
        "HttpUrl" | "AnyUrl" | "AnyHttpUrl" => Type::Url,
        "bytes" => Type::Bytes,
        "list" | "List" | "set" | "tuple" => Type::List(Box::new(Type::Other("Any".into()))),
        "dict" | "Dict" => Type::Dict(Box::new(Type::Other("Any".into()))),
        _ => return class_type(t, file, sources),
    };
    (ty, false)
}

/// A class of the project: an enumeration's values, else the class itself.
fn class_type(t: &str, file: &Rc<PyFile>, sources: &mut Sources) -> (Type, bool) {
    let name = t.split('(').next().unwrap_or(t).trim();
    let Some(found) = sources.class(file, name) else { return (Type::Other(t.into()), false) };
    let (family, outside) = sources.family(&found);
    if outside.iter().any(|b| matches!(b.as_str(), "Enum" | "StrEnum" | "IntEnum" | "TextChoices" | "IntegerChoices")) {
        let values: Vec<String> = family.iter().flat_map(|f| f.class().assigns.iter()).filter_map(|a| a.value.clone()).map(|v| choice(&v)).filter(|v| is_plain(v)).collect();
        if !values.is_empty() {
            return (Type::Choice(values), false);
        }
    }
    (Type::Class(name.into()), false)
}

/// `"new", "New"` of `TextChoices`, `("new", "New")`: the value comes first.
fn choice(v: &str) -> String {
    let inner = v.strip_prefix('(').and_then(|v| v.strip_suffix(')')).unwrap_or(v);
    split(inner, ',').into_iter().next().unwrap_or_default()
}

/// The types of SQLAlchemy.
fn sql_type(t: &str, file: &Rc<PyFile>, sources: &mut Sources) -> Option<(Type, Option<u32>)> {
    let name = last(t.split('(').next().unwrap_or(t)).to_string();
    let args = call(t).map(|(_, a)| a).unwrap_or_default();
    let length = args.0.first().map(String::as_str).or_else(|| arg(&args, "length")).and_then(|n| n.parse().ok());
    Some(match name.as_str() {
        "Integer" | "BigInteger" | "SmallInteger" | "INTEGER" | "BIGINT" => (Type::Int, None),
        "String" | "Unicode" | "VARCHAR" | "CHAR" => (Type::Str, length),
        "Text" | "UnicodeText" | "TEXT" => (Type::Str, None),
        "Boolean" | "BOOLEAN" => (Type::Bool, None),
        "Float" | "Double" | "REAL" => (Type::Float, None),
        "Numeric" | "DECIMAL" | "NUMERIC" => (Type::Decimal, None),
        "Date" => (Type::Date, None),
        "DateTime" | "TIMESTAMP" => (Type::DateTime, None),
        "Time" => (Type::Time, None),
        "Interval" => (Type::Duration, None),
        "Uuid" | "UUID" => (Type::Uuid, None),
        "JSON" | "JSONB" => (Type::Json, None),
        "LargeBinary" | "BYTEA" => (Type::Bytes, None),
        "ARRAY" => (Type::List(Box::new(args.0.first().and_then(|t| sql_type(t, file, sources)).map_or(Type::Other("Any".into()), |(t, _)| t))), None),
        "Enum" => {
            let first = args.0.first()?;
            if is_plain(first) {
                (Type::Choice(args.0.clone()), None)
            } else {
                (class_type(first, file, sources).0, None)
            }
        }
        _ => return None,
    })
}

fn column(name: &str, annotation: Option<&str>, value: Option<&str>, file: &Rc<PyFile>, sources: &mut Sources) -> Option<Field> {
    let made = value.and_then(call);
    let is_column = made.as_ref().is_some_and(|(n, _)| matches!(n.as_str(), "Column" | "mapped_column"));
    let mapped = annotation.filter(|a| a.starts_with("Mapped["));
    if !is_column && (mapped.is_none() || made.is_some()) {
        // `relationship(...)` and what is not a column.
        return None;
    }
    let mut f = plain(name, Type::Other("Any".into()));
    if let Some(a) = mapped {
        (f.ty, f.optional) = type_of(a, file, sources);
    }
    let Some((_, args)) = made else { return Some(f) };
    let mut positional = args.0.iter().filter(|a| ts::literal_string(a).is_none());
    for a in positional.by_ref() {
        if last(a.split('(').next().unwrap_or("")) == "ForeignKey" {
            f.foreign = call(a).and_then(|(_, a)| ts::literal_string(a.0.first()?));
        } else if let Some((ty, length)) = sql_type(a, file, sources) {
            f.max_length = length;
            // The annotation knows more than the column.
            if mapped.is_none() {
                f.ty = ty;
            }
        }
    }
    f.primary = arg(&args, "primary_key") == Some("True");
    f.unique = arg(&args, "unique") == Some("True");
    if let Some(n) = arg(&args, "nullable") {
        f.optional = n == "True";
    } else if mapped.is_none() {
        f.optional = !f.primary;
    }
    if mapped.is_none() && f.foreign.is_some() && matches!(f.ty, Type::Other(_)) {
        f.ty = Type::Int;
    }
    if let Some(d) = arg(&args, "default") {
        set_default(&mut f, d);
    }
    f.has_default |= ["default_factory", "server_default", "onupdate"].iter().any(|k| arg(&args, k).is_some());
    f.made = f.primary && (f.ty == Type::Int || f.has_default) || arg(&args, "server_default").is_some() && f.ty == Type::DateTime || arg(&args, "onupdate").is_some();
    Some(f)
}

fn django_field(name: &str, (ty, args): &(String, Args), file: &Rc<PyFile>, sources: &mut Sources) -> Option<Field> {
    let is = |k: &str| arg(args, k) == Some("True");
    let mut f = plain(name, Type::Str);
    f.ty = match ty.as_str() {
        "AutoField" | "BigAutoField" | "SmallAutoField" => {
            f.made = true;
            Type::Int
        }
        "IntegerField" | "BigIntegerField" | "SmallIntegerField" | "PositiveIntegerField" | "PositiveSmallIntegerField" | "PositiveBigIntegerField" => Type::Int,
        "FloatField" => Type::Float,
        "DecimalField" => Type::Decimal,
        "BooleanField" | "NullBooleanField" => Type::Bool,
        "CharField" | "TextField" | "SlugField" | "FilePathField" | "GenericIPAddressField" | "FileField" | "ImageField" => Type::Str,
        "EmailField" => Type::Email,
        "URLField" => Type::Url,
        "DateField" => Type::Date,
        "DateTimeField" => Type::DateTime,
        "TimeField" => Type::Time,
        "DurationField" => Type::Duration,
        "UUIDField" => Type::Uuid,
        "BinaryField" => Type::Bytes,
        "JSONField" => Type::Json,
        "ForeignKey" | "OneToOneField" | "ManyToManyField" => {
            let to = args.0.first().map(String::as_str).or_else(|| arg(args, "to"))?;
            f.foreign = Some(ts::literal_string(to).unwrap_or_else(|| to.to_string()));
            if ty == "ManyToManyField" {
                f.has_default = true;
                Type::List(Box::new(Type::Int))
            } else {
                Type::Int
            }
        }
        t if t.ends_with("Field") => Type::Other(t.into()),
        _ => return None,
    };
    if ty == "GenericIPAddressField" {
        f.example = Some(IP.into());
    }
    if let Some(c) = arg(args, "choices") {
        let of = c.strip_suffix(".choices").unwrap_or(c);
        if let (Type::Choice(v), _) = class_type(of, file, sources) {
            f.ty = Type::Choice(v);
        }
    }
    f.optional = is("null");
    f.primary = is("primary_key");
    f.unique = is("unique");
    f.made |= is("auto_now") || is("auto_now_add") || arg(args, "editable") == Some("False");
    f.has_default |= f.made || is("blank");
    f.max_length = arg(args, "max_length").and_then(|n| n.parse().ok());
    if let Some(d) = arg(args, "default") {
        set_default(&mut f, d);
    }
    Some(f)
}

const IP: &str = "\"127.0.0.1\"";

/// The type of a serializer's field with `choices`: `["a", "b"]`, `[("a", "First")]`,
/// `Size.choices`.
fn choices(args: &Args, file: &Rc<PyFile>, sources: &mut Sources) -> Type {
    let Some(list) = args.0.first().map(String::as_str).or_else(|| arg(args, "choices")) else { return Type::Str };
    if let Some(of) = list.strip_suffix(".choices") {
        return match class_type(of, file, sources).0 {
            Type::Choice(v) => Type::Choice(v),
            _ => Type::Str,
        };
    }
    let values: Vec<String> = ts::expression(list, |n, s| {
        let mut c = n.walk();
        let first = |e: tree_sitter::Node| ts::text(if e.kind() == "tuple" { e.named_child(0).unwrap_or(e) } else { e }, s).to_string();
        n.named_children(&mut c).map(first).filter(|v| is_plain(v)).collect()
    })
    .unwrap_or_default();
    if values.is_empty() { Type::Str } else { Type::Choice(values) }
}

/// The type of `child=serializers.IntegerField()`.
fn child_type(args: &Args, file: &Rc<PyFile>, sources: &mut Sources) -> Option<Type> {
    let made = call(arg(args, "child")?)?;
    match made.0.as_str() {
        "ChoiceField" => Some(choices(&made.1, file, sources)),
        t if t.ends_with("Serializer") => Some(Type::Class(t.into())),
        _ => django_field("", &made, file, sources).map(|f| f.ty),
    }
}

fn serializer_field(name: &str, (ty, args): &(String, Args), file: &Rc<PyFile>, sources: &mut Sources) -> Option<Field> {
    let many = arg(args, "many") == Some("True");
    let mut f = match ty.as_str() {
        "SerializerMethodField" | "ReadOnlyField" | "HiddenField" | "StringRelatedField" | "HyperlinkedIdentityField" => Field { made: true, ..plain(name, Type::Str) },
        "PrimaryKeyRelatedField" => plain(name, Type::Int),
        "SlugRelatedField" | "HyperlinkedRelatedField" | "RegexField" => plain(name, Type::Str),
        "IPAddressField" => Field { example: Some(IP.into()), ..plain(name, Type::Str) },
        "ListField" => plain(name, Type::List(Box::new(child_type(args, file, sources).unwrap_or(Type::Str)))),
        "MultipleChoiceField" => plain(name, Type::List(Box::new(choices(args, file, sources)))),
        "DictField" => plain(name, child_type(args, file, sources).map_or(Type::Json, |t| Type::Dict(Box::new(t)))),
        "ChoiceField" => plain(name, choices(args, file, sources)),
        t if t.ends_with("Serializer") => plain(name, Type::Class(t.into())),
        _ => django_field(name, &(ty.clone(), args.clone()), file, sources)?,
    };
    if many {
        f.ty = Type::List(Box::new(f.ty));
    }
    f.optional = arg(args, "allow_null") == Some("True");
    f.made |= arg(args, "read_only") == Some("True");
    f.has_default |= f.made || arg(args, "required") == Some("False");
    // The usual values are 1 and "string".
    if let Some(least) = arg(args, "min_value").filter(|v| v.parse::<f64>().is_ok_and(|n| n > 1.5)) {
        f.example = Some(least.into());
    }
    if let Some(least) = arg(args, "min_length").and_then(|v| v.parse::<usize>().ok()).filter(|n| f.ty == Type::Str && (7..=256).contains(n)) {
        f.example = Some(format!("\"{}\"", "string".chars().cycle().take(least).collect::<String>()));
    }
    Some(f)
}
