//! The Alembic migration that makes the table, written from the model: its columns are read
//! from the source, so nothing connects to a database.

use super::{Entity, Part, Plan, Project};
use crate::classes::PyFile;
use crate::models::{arg, call, Field, Kind, Type};
use crate::ts;
use i18n::{tr, trf};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The types of `sqlalchemy` a column can be written with as it stands in the model.
const TYPES: &[&str] = &[
    "BigInteger", "Boolean", "Date", "DateTime", "Double", "Float", "Integer", "Interval", "JSON", "LargeBinary", "Numeric", "SmallInteger", "String", "Text", "Time", "Unicode", "UnicodeText", "Uuid",
];

/// `revision` and `down_revision` of a migration.
fn revision(src: &str) -> Option<(String, Vec<String>)> {
    let of = |name: &str| {
        src.lines().find_map(|l| {
            let rest = l.strip_prefix(name)?;
            let (head, value) = rest.split_once('=')?;
            (head.trim().is_empty() || head.trim_start().starts_with(':')).then(|| value.split('#').next().unwrap_or(value).trim().to_string())
        })
    };
    let id = ts::literal_string(&of("revision")?)?;
    let down = of("down_revision")?;
    let downs = ts::expression(&down, |n, s| if n.kind() == "string" { ts::string_value(n, s).into_iter().collect() } else { ts::string_list(n, s) }).unwrap_or_default();
    Some((id, downs))
}

/// The folder of the migrations nearest to the model.
fn folder(p: &Project, e: &Entity) -> Option<PathBuf> {
    let is_one = |f: &PyFile| f.src.contains("down_revision") && revision(&f.src).is_some();
    if let Some(f) = p.nearest(&e.file.path, is_one) {
        return f.path.parent().map(Path::to_path_buf);
    }
    let env = p.nearest(&e.file.path, |f| f.path.file_name().is_some_and(|n| n == "env.py") && f.src.contains("alembic"))?;
    Some(env.path.parent()?.join("versions"))
}

/// A column's type as `sa.String(length=50)`; None when it is not known here.
fn column_type(e: &Entity, f: &Field) -> Option<String> {
    let args = e.value(&f.name).and_then(call).map(|(_, a)| a).unwrap_or_default();
    for a in args.0.iter().map(String::as_str).chain(arg(&args, "sa_type")).chain(arg(&args, "sa_column")) {
        let name = a.split('(').next().unwrap_or(a);
        let short = name.rsplit('.').next().unwrap_or(name).trim();
        if ts::literal_string(a).is_some() || short == "ForeignKey" {
            continue;
        }
        if !TYPES.contains(&short) {
            return None;
        }
        // Arguments that name something else are not known in the migration.
        let inner = a.split_once('(').map_or("", |(_, i)| i.trim_end_matches(')'));
        let plain = inner.split(',').all(|v| {
            let v = v.rsplit('=').next().unwrap_or(v).trim();
            v.is_empty() || matches!(v, "True" | "False" | "None") || v.chars().all(|c| c.is_ascii_digit())
        });
        return plain.then(|| format!("sa.{short}({inner})"));
    }
    Some(match &f.ty {
        Type::Int => "sa.Integer()".into(),
        Type::Float => "sa.Float()".into(),
        Type::Decimal => "sa.Numeric()".into(),
        Type::Bool => "sa.Boolean()".into(),
        Type::Str | Type::Email => f.max_length.map_or("sa.String()".into(), |n| format!("sa.String(length={n})")),
        Type::Date => "sa.Date()".into(),
        Type::DateTime => "sa.DateTime()".into(),
        Type::Time => "sa.Time()".into(),
        Type::Duration => "sa.Interval()".into(),
        Type::Uuid => "sa.Uuid()".into(),
        Type::Bytes => "sa.LargeBinary()".into(),
        _ => return None,
    })
}

/// `server_default` as the migration has it. Err: it is not known here.
fn server_default(e: &Entity, f: &Field) -> Result<Option<String>, ()> {
    let Some((_, args)) = e.value(&f.name).and_then(call) else { return Ok(None) };
    let Some(v) = arg(&args, "server_default") else { return Ok(None) };
    if ts::literal_string(v).is_some() {
        return Ok(Some(v.to_string()));
    }
    let bare = v.strip_prefix("sa.").unwrap_or(v);
    let known = bare == "func.now()" || bare.starts_with("text(") && call(bare).is_some_and(|(_, a)| a.0.len() == 1 && ts::literal_string(&a.0[0]).is_some());
    if known { Ok(Some(format!("sa.{bare}"))) } else { Err(()) }
}

/// A number made from the text: the same model gives the same revision.
fn id_of(text: &str, taken: &BTreeSet<String>) -> String {
    let mut n: u64 = 0xcbf2_9ce4_8422_2325;
    loop {
        for b in text.bytes() {
            n = (n ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
        let id = format!("{:012x}", n >> 16);
        if !taken.contains(&id) {
            return id;
        }
    }
}

pub fn plan(p: &Project, e: &Entity, plan: &mut Plan) {
    let Some(dir) = folder(p, e) else {
        plan.notes.push(tr("No Alembic migrations in the project: no migration is made").into());
        return;
    };
    let sqlmodel = matches!(e.model.kind, Kind::SqlModel { .. });
    // SQLModel names a table after the class.
    let Some(table) = e.model.table.clone().or_else(|| sqlmodel.then(|| e.name().to_lowercase())) else {
        plan.notes.push(trf("The table name of {name} is not in its class: make the migration with Alembic", &[("name", e.name())]));
        return;
    };
    let mut all: Vec<(String, Vec<String>, &Path)> = Vec::new();
    for f in p.files.iter().filter(|f| f.path.parent() == Some(&dir)) {
        if let Some((id, downs)) = revision(&f.src) {
            all.push((id, downs, &f.path));
        }
        let quoted = [format!("'{table}'"), format!("\"{table}\"")];
        if super::edit::calls(&f.src, "create_table").iter().any(|(_, t)| quoted.iter().any(|q| t.split_once('(').is_some_and(|(_, a)| a.trim_start().starts_with(q)))) {
            plan.notes.push(trf("The table {table} has a migration already: {file}", &[("table", &table), ("file", &f.path.file_name().unwrap_or_default().to_string_lossy())]));
            return;
        }
    }
    let before: BTreeSet<&String> = all.iter().flat_map(|(_, d, _)| d).collect();
    let heads: Vec<&String> = all.iter().map(|(id, ..)| id).filter(|id| !before.contains(id)).collect();
    if heads.len() > 1 {
        plan.notes.push(tr("The migrations have several heads: merge them, then make the migration with Alembic").into());
        return;
    }
    let own_table = e.written.iter().any(|a| a.name == "__table_args__");
    let mut columns = String::new();
    let (mut more, mut indexes) = (String::new(), Vec::new());
    for f in &e.model.fields {
        let (Some(ty), Ok(default)) = (column_type(e, f), server_default(e, f)) else {
            plan.notes.push(trf("The column {name} has a type that is not known here: make the migration with Alembic", &[("name", &f.name)]));
            return;
        };
        let default = default.map(|d| format!("server_default={d}, ")).unwrap_or_default();
        columns.push_str(&format!("        sa.Column(\"{}\", {ty}, {default}nullable={}),\n", f.name, if f.optional && !f.primary { "True" } else { "False" }));
        let args = e.value(&f.name).and_then(call).map(|(_, a)| a).unwrap_or_default();
        if let Some(to) = &f.foreign {
            let key = args.0.iter().filter_map(|a| call(a)).find(|(n, _)| n == "ForeignKey").map(|(_, a)| a).unwrap_or_default();
            let rules: String = ["ondelete", "onupdate"].iter().filter_map(|k| Some(format!(", {k}={}", arg(&key, k)?))).collect();
            more.push_str(&format!("        sa.ForeignKeyConstraint([\"{}\"], [\"{to}\"]{rules}),\n", f.name));
        }
        if arg(&args, "index") == Some("True") {
            indexes.push((f.name.clone(), f.unique));
        } else if f.unique && !f.primary {
            more.push_str(&format!("        sa.UniqueConstraint(\"{}\"),\n", f.name));
        }
    }
    more.push_str(&format!("        sa.PrimaryKeyConstraint(\"{}\"),\n", e.primary.name));
    let taken = all.iter().map(|(id, ..)| id.clone()).collect();
    // `0001`, `0002`: numbers go on; anything else gets an id.
    let numbers: Option<Vec<u32>> = all.iter().map(|(id, ..)| id.parse().ok().filter(|_| id.len() <= 4)).collect();
    let id = match numbers.filter(|n| !n.is_empty()) {
        Some(n) => format!("{:0width$}", n.iter().max().copied().unwrap_or(0) + 1, width = all[0].0.len()),
        None => id_of(&format!("{table}{columns}{more}"), &taken),
    };
    let up_index: String = indexes.iter().map(|(n, unique)| format!("    op.create_index(op.f(\"ix_{table}_{n}\"), \"{table}\", [\"{n}\"], unique={})\n", if *unique { "True" } else { "False" })).collect();
    let down_index: String = indexes.iter().rev().map(|(n, _)| format!("    op.drop_index(op.f(\"ix_{table}_{n}\"), table_name=\"{table}\")\n")).collect();
    let head = heads.first().map_or("None".to_string(), |h| format!("\"{h}\""));
    let text = format!(
        "\"\"\"create {table}\n\nRevision ID: {id}\nRevises: {}\n\"\"\"\nimport sqlalchemy as sa\nfrom alembic import op\n\nrevision = \"{id}\"\ndown_revision = {head}\nbranch_labels = None\ndepends_on = None\n\n\ndef upgrade():\n    op.create_table(\n        \"{table}\",\n{columns}{more}    )\n{up_index}\n\ndef downgrade():\n{down_index}    op.drop_table(\"{table}\")\n",
        heads.first().map_or("", |h| h.as_str())
    );
    if own_table {
        plan.notes.push(tr("__table_args__ of the model is not in the migration: add it there").into());
    }
    p.change(plan, Part::Migration, &dir.join(format!("{id}_create_{table}.py")), |_| text);
}
