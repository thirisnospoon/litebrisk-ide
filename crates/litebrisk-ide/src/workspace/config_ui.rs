//! Configuration files (crate `configs`): Dockerfile, Compose, GitHub workflows,
//! pyproject.toml, package.json, pre-commit, and files that name their schema. Problems with
//! explanations, completion, documentation, Go to Declaration, and the schema's name for the
//! status bar.
//!
//! Nothing here starts Docker. A schema on the web is loaded after the user agreed to its site
//! (crate::schemas), and not in a project that is not trusted.

use super::lsp_ui::NavPos;
use super::problems_ui::Intent;
use super::refactor_ui::pos_of;
use super::{PopupItem, Target, Workspace};
use crate::editor::{Anchor, DiagSource, Editor};
use crate::schemas;
use configs::builtin::Known;
use configs::caret::{caret, Caret, Place};
use configs::compose::{self, Kind, Ref};
use configs::dockerfile::{self, Wanted};
use configs::schema::{self, Item, Schema};
use configs::tree::{self, Format, Node, Step};
use futures::FutureExt;
use gpui::{div, Context, Entity, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, Task, Window};
use i18n::{tr, trf};
use lint::{Diagnostic, Severity};
use lsp::CompletionItem;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use syntax::Lang;

/// Bigger files are data, not configuration.
const MAX_TEXT: usize = 1 << 20;
/// How long the engine may take to tell its images, and how long they are remembered.
const DOCKER_PATIENCE: Duration = Duration::from_millis(400);
const DOCKER_KEEP: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Docker,
    Tree(Format),
}

fn sort_of(path: &Path) -> Option<Sort> {
    let name = path.file_name()?.to_string_lossy();
    if run::devcontainer::is_dockerfile(&name) {
        return Some(Sort::Docker);
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "json" | "jsonc" | "toml" | "yaml" | "yml") {
        return None;
    }
    Format::of(Lang::from_path(path)?).map(Sort::Tree)
}

pub(crate) fn is_config_file(path: &Path) -> bool {
    sort_of(path).is_some()
}

/// Where the schema a file names comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Source {
    Disk(PathBuf),
    Web(String),
}

#[derive(Clone)]
enum Loaded {
    /// Being read.
    Pending,
    /// With the time its file was changed, for one on the disk.
    Ready(Arc<Schema>, Option<SystemTime>),
    Failed(String),
}

/// The schemas files of this window name, and Docker's images.
#[derive(Default)]
pub(super) struct Configs {
    schemas: HashMap<Source, Loaded>,
    images: Option<(Instant, Vec<String>)>,
}

/// The schema a file is checked by.
#[derive(Clone)]
enum Rule {
    Known(Known),
    Named(Arc<Schema>),
}

impl Rule {
    fn schema(&self) -> &Schema {
        match self {
            Rule::Known(k) => k.schema(),
            Rule::Named(s) => s,
        }
    }
}

/// `a/../b` → `b`, without asking the disk.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// The schema a file names itself. Paths that lead out of the project are not followed.
fn named(root: &Path, path: &Path, format: Format, text: &str) -> Option<Source> {
    let name = schemas::named(format, text).filter(|n| !schemas::is_meta(n))?;
    if schemas::is_remote(&name) {
        return schemas::host(&name).map(|_| Source::Web(name));
    }
    let file = plain(&schemas::relative(path.parent()?, name.split('#').next()?)?);
    file.starts_with(root).then_some(Source::Disk(file))
}

fn known(root: &Path, path: &Path) -> Option<Known> {
    Known::of(&path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/"))
}

// --- Problems -------------------------------------------------------------------------------

fn schema_problem(what: &schema::What) -> (Severity, String) {
    use schema::What::*;
    let one = |t: &str, k: &str, v: &str| (Severity::Warning, trf(t, &[(k, v)]));
    match what {
        UnknownKey(k) => one("'{key}' is not known here", "key", k),
        RepeatedKey(k) => one("'{key}' is there twice: only one of the values counts", "key", k),
        MissingKey(k) => one("'{key}' is missing", "key", k),
        Type(t) => one("Should be: {type}", "type", t),
        Values(v) => one("Should be one of: {values}", "values", &v.join(", ")),
        Pattern(p) => one("Does not have the form {pattern}", "pattern", p),
        Least(n) => one("Should be at least {n}", "n", &n.to_string()),
        Most(n) => one("Should be at most {n}", "n", &n.to_string()),
        Deprecated(k, why) if why.is_empty() => (Severity::Weak, trf("'{key}' is outdated", &[("key", k)])),
        Deprecated(k, why) => (Severity::Weak, trf("'{key}' is outdated: {why}", &[("key", k), ("why", why)])),
    }
}

fn docker_problem(what: &dockerfile::What) -> (Severity, String) {
    use dockerfile::What::*;
    let name = |t: &str, n: &str| trf(t, &[("name", n)]);
    match what {
        UnknownInstruction(n) => (Severity::Error, name("Docker has no instruction '{name}'", n)),
        BeforeFrom(n) => (Severity::Error, name("{name} before the first FROM: only ARG may stand there", n)),
        StageLater(n) => (Severity::Error, name("The stage '{name}' is defined later: a stage can use only those above it", n)),
        NoStage(n) => (Severity::Error, name("There is no stage {name} above", n)),
        StageTwice(n) => (Severity::Warning, name("There is a stage '{name}' already", n)),
        Latest(n) => (Severity::Warning, name("'{name}' without a version is a different image after each release: name a tag", n)),
        SingleQuotes => (Severity::Error, tr("With single quotes this is not a list for Docker, and a shell gets it as it stands: use double quotes").into()),
        ShellForm(n) => (Severity::Weak, name("{name} written like this runs in a shell, which does not pass the stop signal on: use the form [\"program\", \"argument\"]", n)),
        NoVariables => (Severity::Warning, tr("No shell runs this form, so the variable is not replaced").into()),
        LostCd => (Severity::Warning, tr("The next instruction starts in the old folder again: use WORKDIR").into()),
        OnlyLast(n) => (Severity::Warning, name("Only the last {name} of a stage counts, and another one follows", n)),
    }
}

/// The folders a Dockerfile may be built from: its own, the project, and the build contexts of
/// the project's Compose files.
fn contexts(root: &Path, dockerfile: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = dockerfile.parent().map(Path::to_path_buf).into_iter().chain([root.to_path_buf()]).collect();
    for name in ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"] {
        let file = root.join(name);
        if std::fs::metadata(&file).map_or(true, |m| m.len() > MAX_TEXT as u64) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let Some(tree) = tree::parse(Format::Yaml, &text) else { continue };
        let found = compose::refs(&tree, &text).into_iter().filter(|r| r.kind == Kind::Context);
        out.extend(found.filter_map(|r| schemas::relative(root, &r.name)).map(|p| plain(&p)));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(p.clone()));
    out
}

/// A path of the build context: with wildcards the folder before them has to be there.
fn is_there(context: &Path, name: &str) -> bool {
    let fixed = match name.find(['*', '?', '[']) {
        Some(i) => &name[..name[..i].rfind('/').map_or(0, |k| k + 1)],
        None => name,
    };
    // Docker reads `/a` as `a` in the context.
    let fixed = fixed.trim_start_matches('/');
    fixed.is_empty() || schemas::relative(context, fixed).is_none_or(|p| p.exists())
}

/// The problems of a file. Reads folders: not on the UI thread.
fn problems(root: &Path, path: &Path, sort: Sort, text: &str, rule: Option<&Rule>) -> Vec<Diagnostic> {
    let mut found: Vec<(&str, Range<usize>, Severity, String)> = Vec::new();
    match sort {
        Sort::Docker => {
            found.extend(dockerfile::check(text).into_iter().map(|p| {
                let (severity, message) = docker_problem(&p.what);
                ("DOCKERFILE", p.range, severity, message)
            }));
            let files = dockerfile::files(text, &dockerfile::parse(text));
            if !files.is_empty() {
                let from = contexts(root, path);
                for (range, name) in files {
                    if name == ".." || name.starts_with("../") {
                        found.push(("DOCKERFILE", range, Severity::Error, tr("Docker does not see files outside the build context").into()));
                    } else if !from.iter().any(|c| is_there(c, &name)) {
                        found.push(("DOCKERFILE", range, Severity::Warning, trf("'{name}' is not in the build context", &[("name", &name)])));
                    }
                }
            }
        }
        Sort::Tree(format) => {
            let Some(file) = tree::parse(format, text) else { return Vec::new() };
            let mut by_schema = schema::repeated_keys(&file);
            by_schema.extend(rule.map(|r| r.schema().check(&file)).unwrap_or_default());
            found.extend(by_schema.into_iter().map(|p| {
                let (severity, message) = schema_problem(&p.what);
                ("SCHEMA", p.range, severity, message)
            }));
            if matches!(rule, Some(Rule::Known(Known::Compose))) {
                found.extend(compose_problems(path, &file, text));
            }
        }
    }
    let diagnostic = |(code, range, severity, message): (&str, Range<usize>, Severity, String)| Diagnostic {
        file: path.to_path_buf(),
        code: code.into(),
        message,
        severity,
        start: pos_of(text, range.start),
        end: pos_of(text, range.end),
        fix: None,
        noqa_line: None,
    };
    found.into_iter().map(diagnostic).collect()
}

fn compose_problems(path: &Path, file: &Node, text: &str) -> Vec<(&'static str, Range<usize>, Severity, String)> {
    let refs = compose::refs(file, text);
    let mut out = Vec::new();
    for r in compose::undefined(file, &refs) {
        let section = r.kind.section().unwrap_or_default();
        out.push(("COMPOSE", r.range, Severity::Error, trf("'{name}' is not in '{section}' of this file", &[("name", &r.name), ("section", section)])));
    }
    for r in refs {
        // Docker makes the folder of a missing bind mount itself, and an env file may be
        // written later: only what a build needs.
        if matches!(r.kind, Kind::Context | Kind::Dockerfile { .. }) && ref_path(path, &r).is_some_and(|p| !p.exists()) {
            out.push(("COMPOSE", r.range, Severity::Warning, trf("There is no '{name}' here", &[("name", &r.name)])));
        }
    }
    out
}

/// The file or folder a name in a Compose file means.
fn ref_path(compose: &Path, r: &Ref) -> Option<PathBuf> {
    let base = compose.parent()?;
    let under = |context: &str, file: &str| Some(plain(&schemas::relative(&schemas::relative(base, context)?, file)?));
    match &r.kind {
        Kind::File | Kind::Context => under(&r.name, "."),
        Kind::Dockerfile { context } => under(context, &r.name),
        Kind::Stage { context, file } => under(context, file),
        _ => None,
    }
}

// --- Completion -----------------------------------------------------------------------------

fn completion(label: String, insert: String, detail: String, kind: u32, doc: String) -> CompletionItem {
    CompletionItem { label, insert, detail, kind, sort: String::new(), range: None, resolve: None, extra: Vec::new(), doc }
}

/// A word that YAML would read as something else than this text.
fn yaml_needs_quotes(t: &str) -> bool {
    let word = matches!(t.to_ascii_lowercase().as_str(), "" | "true" | "false" | "yes" | "no" | "on" | "off" | "null" | "~");
    word || t.parse::<f64>().is_ok() || t.contains(": ") || t.contains(" #") || t.starts_with(|c: char| "&*!|>'\"%@`{}[],#?-:".contains(c) && t != "-")
}

/// What is typed for a key or a value of the schema.
fn typed_text(format: Format, at: &Caret, item: &Item) -> String {
    let nested = item.types.iter().all(|t| matches!(*t, "object" | "array")) && !item.types.is_empty();
    let quote = |t: &str| serde_json::Value::from(t).to_string();
    match (&at.place, at.quoted) {
        (_, true) => item.text.clone(),
        (Place::Key { finished, .. }, false) => {
            let bare = item.text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
            let key = match format {
                Format::Json => quote(&item.text),
                Format::Toml if !bare => quote(&item.text),
                Format::Yaml if yaml_needs_quotes(&item.text) && item.text != "on" => quote(&item.text),
                _ => item.text.clone(),
            };
            match (format, finished) {
                (_, true) => key,
                (Format::Toml, _) => format!("{key} = "),
                (Format::Yaml, _) if nested => format!("{key}:"),
                _ => format!("{key}: "),
            }
        }
        (Place::Value, false) if item.bare => item.text.clone(),
        (Place::Value, false) => match format {
            Format::Yaml if !yaml_needs_quotes(&item.text) => item.text.clone(),
            _ => quote(&item.text),
        },
    }
}

fn schema_items(format: Format, at: &Caret, schema: &Schema) -> Vec<CompletionItem> {
    let kind = if matches!(at.place, Place::Value) { 12 } else { 10 };
    let detail = |i: &Item| if i.required { trf("{types}, needed", &[("types", &i.types.join(" | "))]) } else { i.types.join(" | ") };
    schema.complete(at).iter().map(|i| completion(i.text.clone(), typed_text(format, at, i), detail(i), kind, i.doc.clone())).collect()
}

/// The entries of `folder` in the first of `contexts` that has it.
fn folder_items(contexts: &[PathBuf], folder: &str) -> Vec<CompletionItem> {
    let dirs = contexts.iter().filter_map(|c| schemas::relative(c, if folder.is_empty() { "." } else { folder }));
    let Some(list) = dirs.into_iter().find_map(|d| std::fs::read_dir(d).ok()) else { return Vec::new() };
    let mut found: Vec<(bool, String)> = list.flatten().take(2000).filter_map(|e| Some((!e.file_type().ok()?.is_dir(), e.file_name().into_string().ok()?))).collect();
    found.retain(|(_, n)| n != ".git" && n != "__pycache__");
    found.sort();
    found
        .into_iter()
        .map(|(file, n)| {
            let insert = if file { n.clone() } else { format!("{n}/") };
            completion(n, insert, String::new(), if file { 17 } else { 19 }, String::new())
        })
        .collect()
}

enum Offer {
    Items(Vec<CompletionItem>),
    /// With the images of this machine.
    AndImages(Vec<CompletionItem>),
}

/// What can be typed at `byte`, and where the word begins. Reads folders.
fn offers(root: &Path, path: &Path, sort: Sort, text: &str, byte: usize, rule: Option<&Rule>) -> Option<(Offer, usize)> {
    match sort {
        Sort::Docker => {
            let (wanted, start) = dockerfile::wanted(text, byte)?;
            let stages = |s: Vec<String>| s.into_iter().map(|n| completion(n.clone(), n, tr("stage").into(), 9, String::new())).collect();
            Some((
                match wanted {
                    Wanted::Instruction => Offer::Items(dockerfile::INSTRUCTIONS.iter().map(|(n, d)| completion(n.to_string(), format!("{n} "), String::new(), 14, d.to_string())).collect()),
                    Wanted::Image(s) | Wanted::From(s) => Offer::AndImages(stages(s)),
                    Wanted::Flag(i) => Offer::Items(dockerfile::flags(&i).iter().map(|f| completion(f.to_string(), f.to_string(), String::new(), 5, String::new())).collect()),
                    Wanted::File(dir) => Offer::Items(folder_items(&contexts(root, path), &dir)),
                    Wanted::Variable(v) => Offer::Items(v.into_iter().map(|n| completion(n.clone(), n, String::new(), 6, String::new())).collect()),
                },
                start,
            ))
        }
        Sort::Tree(format) => {
            let rule = rule?;
            let at = caret(format, text, byte)?;
            let mut items = schema_items(format, &at, rule.schema());
            if matches!(rule, Rule::Known(Known::Compose)) {
                let keys: Vec<&str> = at.path.iter().map(|s| if let Step::Key(k) = s { k.as_str() } else { "#" }).collect();
                if at.place == Place::Value && matches!(keys[..], ["services", _, "image"]) {
                    return Some((Offer::AndImages(items), at.start));
                }
                if let Some(section) = compose::wanted(&at.path).and_then(|k| k.section()) {
                    let mut path = at.path.clone();
                    if matches!(at.place, Place::Key { .. }) {
                        path.push(Step::Key(String::new()));
                    }
                    let own = matches!(path.get(1), Some(Step::Key(s)) if section == "services" && !s.is_empty()).then(|| keys[1].to_string());
                    let names = compose::names(text, section).into_iter().filter(|n| Some(n) != own.as_ref());
                    let item = |n: String| Item { text: n, ..Default::default() };
                    let known: Vec<CompletionItem> = names.map(|n| completion(n.clone(), typed_text(format, &at, &item(n)), section.into(), 9, String::new())).collect();
                    items.splice(0..0, known);
                }
            }
            Some((Offer::Items(items), at.start))
        }
    }
}

// --- Documentation --------------------------------------------------------------------------

fn about(sort: Sort, text: &str, byte: usize, rule: Option<&Rule>) -> Option<String> {
    let Sort::Tree(format) = sort else {
        let (name, what) = dockerfile::describe(text, byte)?;
        return Some(format!("**{name}**\n\n{what}"));
    };
    let (path, _) = tree::parse(format, text)?.at(byte)?;
    let a = rule?.schema().about(&path)?;
    let mut out = format!("**{}**", a.name);
    if !a.types.is_empty() {
        out += &format!(" `{}`", a.types.join(" | "));
    }
    if a.deprecated {
        out += &format!("\n\n{}", tr("Outdated"));
    }
    if !a.doc.is_empty() {
        out += &format!("\n\n{}", a.doc);
    }
    if !a.values.is_empty() {
        out += &format!("\n\n{} `{}`", tr("Values:"), a.values.join("`, `"));
    }
    if let Some(d) = a.default {
        out += &format!("\n\n{} `{d}`", tr("Default:"));
    }
    Some(out)
}

// --- Go to Declaration ----------------------------------------------------------------------

enum Goal {
    /// A place in this file.
    Here(Range<usize>),
    File(PathBuf, usize),
    Variable(String),
    /// The uses of what is defined at the caret.
    Uses(String, Vec<Range<usize>>),
    Nothing(String),
}

fn goal(root: &Path, path: &Path, sort: Sort, text: &str, byte: usize, rule: Option<&Rule>) -> Option<Goal> {
    let no_file = |n: &str| Goal::Nothing(trf("There is no '{name}' here", &[("name", n)]));
    if sort == Sort::Docker {
        return Some(match dockerfile::target(text, byte)? {
            dockerfile::Target::Here(r) => Goal::Here(r),
            dockerfile::Target::File(name) => {
                let found = contexts(root, path).iter().filter_map(|c| schemas::relative(c, name.trim_start_matches('/'))).find(|p| p.is_file());
                found.map_or_else(|| no_file(&name), |p| Goal::File(plain(&p), 0))
            }
        });
    }
    if !matches!(rule, Some(Rule::Known(Known::Compose))) {
        return None;
    }
    let file = tree::parse(Format::Yaml, text)?;
    let refs = compose::refs(&file, text);
    let on = |r: &Range<usize>| (r.start..=r.end).contains(&byte);
    // `${TAG}` stands inside other names.
    if let Some(r) = refs.iter().filter(|r| on(&r.range)).min_by_key(|r| r.range.len()) {
        return Some(match &r.kind {
            Kind::Variable => Goal::Variable(r.name.clone()),
            Kind::File | Kind::Context | Kind::Dockerfile { .. } | Kind::Stage { .. } => {
                let mut p = ref_path(path, r)?;
                if r.kind == Kind::Context && p.is_dir() {
                    p = p.join("Dockerfile");
                }
                if !p.is_file() {
                    return Some(no_file(&r.name));
                }
                let line = match r.kind {
                    Kind::Stage { .. } => std::fs::read_to_string(&p).ok().and_then(|t| {
                        let stages = dockerfile::stages(&t, &dockerfile::parse(&t));
                        let at = stages.into_iter().filter_map(|s| s.name).find(|(n, _)| n.eq_ignore_ascii_case(&r.name))?.1;
                        Some(pos_of(&t, at.start).line)
                    }),
                    _ => None,
                };
                Goal::File(p, line.unwrap_or(0))
            }
            kind => match compose::definition(&file, kind, &r.name) {
                Some(d) => Goal::Here(d),
                None => Goal::Nothing(trf("'{name}' is not in '{section}' of this file", &[("name", &r.name), ("section", kind.section()?)])),
            },
        });
    }
    let (kind, name) = compose::defined_at(&file, byte)?;
    let uses: Vec<_> = refs.into_iter().filter(|r| r.kind == kind && r.name == name).map(|r| r.range).collect();
    Some(if uses.is_empty() { Goal::Nothing(trf("'{name}' is not used in this file", &[("name", &name)])) } else { Goal::Uses(name, uses) })
}

// --- The window's part ----------------------------------------------------------------------

/// What a request needs to know of the file.
struct Asked {
    path: PathBuf,
    sort: Sort,
    text: String,
    rule: Option<Rule>,
}

impl Workspace {
    fn may_load(&self, url: &str) -> bool {
        let agreed = schemas::host(url).is_some_and(|h| settings::current().schema_hosts.contains(&h));
        agreed && !platform::trust::restricted()
    }

    fn named_schema(&self, path: &Path, sort: Sort, text: &str) -> Option<Source> {
        match sort {
            Sort::Tree(format) => named(&self.root, path, format, text),
            Sort::Docker => None,
        }
    }

    fn rule(&self, path: &Path, sort: Sort, text: &str) -> Option<Rule> {
        let own = self.named_schema(path, sort, text).and_then(|s| match self.configs.schemas.get(&s) {
            Some(Loaded::Ready(s, _)) => Some(Rule::Named(s.clone())),
            _ => None,
        });
        own.or_else(|| known(&self.root, path).filter(|_| sort != Sort::Docker).map(Rule::Known))
    }

    fn asked(&self, ed: &Entity<Editor>, cx: &Context<Self>) -> Option<Asked> {
        let e = ed.read(cx);
        let path = e.path.clone()?;
        let sort = sort_of(&path).filter(|_| settings::config_files() && e.buffer.rope().len_bytes() <= MAX_TEXT)?;
        let text = e.text_string();
        let rule = self.rule(&path, sort, &text);
        Some(Asked { path, sort, text, rule })
    }

    /// Reads or loads a schema that is not here yet; the files are checked again after it.
    fn want_schema(&mut self, source: Source, cx: &mut Context<Self>) {
        let changed = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let need = match (self.configs.schemas.get(&source), &source) {
            (None, Source::Disk(_)) => true,
            (None, Source::Web(url)) => self.may_load(url),
            (Some(Loaded::Ready(_, was)), Source::Disk(p)) => changed(p) != *was,
            (Some(Loaded::Failed(_)), Source::Disk(p)) => p.is_file(),
            _ => false,
        };
        if !need {
            return;
        }
        // A changed file: the old schema goes on until the new one is read.
        if !matches!(self.configs.schemas.get(&source), Some(Loaded::Ready(..))) {
            self.configs.schemas.insert(source.clone(), Loaded::Pending);
        }
        let hosts = settings::current().schema_hosts;
        let from = source.clone();
        let task = cx.background_executor().spawn(async move {
            match &from {
                Source::Disk(p) => (schemas::from_disk(p), changed(p)),
                Source::Web(url) => (schemas::load(url, &|h| hosts.iter().any(|a| a == h)), None),
            }
        });
        cx.spawn(async move |this, cx| {
            let (res, time) = task.await;
            let _ = this.update(cx, |this, cx| {
                let failed_before = matches!(this.configs.schemas.get(&source), Some(Loaded::Failed(_)));
                let now = match res {
                    Ok(s) => Loaded::Ready(Arc::new(s), time),
                    Err(e) => Loaded::Failed(e),
                };
                if let (Loaded::Failed(e), Source::Web(url)) = (&now, &source) {
                    this.status = trf("Cannot load the schema {url}: {error}", &[("url", url), ("error", e)]);
                }
                let again = !(failed_before && matches!(now, Loaded::Failed(_)));
                this.configs.schemas.insert(source, now);
                if again {
                    this.recheck_configs(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn recheck_configs(&mut self, cx: &mut Context<Self>) {
        let eds: Vec<_> = self.editors().filter(|e| e.read(cx).path.as_deref().is_some_and(is_config_file)).cloned().collect();
        for ed in eds {
            ed.update(cx, |e, _| e.lint_sent = u64::MAX);
            self.schedule_lint(ed, Duration::ZERO, cx);
        }
    }

    /// Part of the as-you-type check.
    pub(super) fn config_check(&mut self, ed: Entity<Editor>, version: u64, text: &str, cx: &mut Context<Self>) {
        let Some(path) = ed.read(cx).path.clone() else { return };
        let Some(sort) = sort_of(&path) else { return };
        if !settings::config_files() || text.len() > MAX_TEXT {
            ed.update(cx, |e, cx| {
                e.schema_name = None;
                e.set_diagnostics(DiagSource::Config, version, Vec::new());
                cx.notify();
            });
            return;
        }
        let source = self.named_schema(&path, sort, text);
        if let Some(s) = source.clone() {
            self.want_schema(s, cx);
        }
        let rule = self.rule(&path, sort, text);
        let name = match (&rule, &source) {
            (Some(Rule::Known(k)), None) => Some(k.title().to_string()),
            (_, Some(s)) => Some(self.schema_title(s)),
            _ => None,
        };
        let (root, text) = (self.root.clone(), text.to_string());
        let task = cx.background_executor().spawn(async move { problems(&root, &path, sort, &text, rule.as_ref()) });
        cx.spawn(async move |_, cx| {
            let diags = task.await;
            let _ = ed.update(cx, |e, cx| {
                let renamed = e.schema_name != name;
                e.schema_name = name;
                if e.set_diagnostics(DiagSource::Config, version, diags) || renamed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn schema_title(&self, source: &Source) -> String {
        let file = match source {
            Source::Disk(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            Source::Web(url) => url.split(['?', '#']).next().unwrap_or(url).trim_end_matches('/').rsplit('/').next().unwrap_or(url).to_string(),
        };
        match self.configs.schemas.get(source) {
            // A title is a line, not a page.
            Some(Loaded::Ready(s, _)) => s.title().filter(|t| !t.trim().is_empty() && t.chars().count() <= 40).map_or(file, |t| t.replace('\n', " ")),
            Some(Loaded::Pending) => trf("{schema}: loading…", &[("schema", &file)]),
            _ => trf("{schema}: not loaded", &[("schema", &file)]),
        }
    }

    /// The name of the schema in the status bar; a click offers what can be done about it.
    pub(super) fn schema_widget(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let ed = self.active_editor()?.clone();
        let name = ed.read(cx).schema_name.clone()?;
        let name = super::fit_text(cx, &name, 12., 200.);
        Some(div().id("sb-schema").flex_shrink_0().whitespace_nowrap().cursor_pointer().child(name).on_click(cx.listener(move |this, _, _, cx| {
            let choices = this.schema_choices(&ed, cx);
            if !choices.is_empty() {
                this.open_intentions(&[], Vec::new(), choices, Vec::new());
                cx.notify();
            }
        })))
    }

    /// Alt+Enter, and a click on the schema's name: whether its site may be asked.
    pub(super) fn schema_choices(&self, ed: &Entity<Editor>, cx: &Context<Self>) -> Vec<PopupItem> {
        let Some(asked) = self.asked(ed, cx) else { return Vec::new() };
        let Some(source @ Source::Web(url)) = &self.named_schema(&asked.path, asked.sort, &asked.text) else { return Vec::new() };
        let Some(host) = schemas::host(url) else { return Vec::new() };
        let agreed = settings::current().schema_hosts.contains(&host);
        let item = |label: String, detail: &str, allow| PopupItem {
            label,
            detail: detail.into(),
            hint: String::new(),
            target: Target::Intention(Box::new(Intent::SchemaHost(host.clone(), allow))),
        };
        let mut out = Vec::new();
        if !matches!(self.configs.schemas.get(source), Some(Loaded::Ready(..) | Loaded::Pending)) {
            out.push(item(trf("Load schemas from {host}", &[("host", &host)]), tr("the site is asked for the file the schema is in, nothing else is sent"), true));
        }
        if agreed {
            out.push(item(trf("Do not load schemas from {host}", &[("host", &host)]), "", false));
        }
        out
    }

    pub(super) fn allow_schema_host(&mut self, host: String, allow: bool, cx: &mut Context<Self>) {
        if allow && platform::trust::restricted() {
            self.status = tr("Schemas are loaded in trusted projects only").into();
            cx.notify();
            return;
        }
        let mut s = settings::current();
        s.schema_hosts.retain(|h| *h != host);
        if allow {
            s.schema_hosts.push(host.clone());
        }
        settings::apply(&s);
        if let Err(e) = settings::save(&s) {
            self.status = trf("Cannot save settings: {err}", &[("err", &e.to_string())]);
        }
        let of_host = |s: &Source| matches!(s, Source::Web(u) if schemas::host(u).as_ref() == Some(&host));
        self.configs.schemas.retain(|s, l| !of_host(s) || allow && matches!(l, Loaded::Ready(..)));
        self.recheck_configs(cx);
        cx.notify();
    }

    /// The images of this machine, when an engine that runs tells them at once.
    fn local_images(&mut self, cx: &mut Context<Self>) -> Task<Vec<String>> {
        if let Some((_, names)) = self.configs.images.as_ref().filter(|(at, _)| at.elapsed() < DOCKER_KEEP) {
            return Task::ready(names.clone());
        }
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let ask = bg.spawn(async {
                let engines = docker::Engine::local().into_iter().filter(docker::Engine::is_running);
                let mut names: Vec<String> = engines.filter_map(|e| docker::Client::new(e).images().ok()).flatten().flat_map(|i| i.tags).filter(|t| !t.contains("<none>")).collect();
                names.sort();
                names.dedup();
                names
            });
            let names = futures::select_biased! {
                n = ask.fuse() => n,
                _ = bg.timer(DOCKER_PATIENCE).fuse() => Vec::new(),
            };
            let _ = this.update(cx, |this, _| this.configs.images = Some((Instant::now(), names.clone())));
            names
        })
    }

    /// Completion in a configuration file; false when the file is none.
    pub(super) fn config_completion(&mut self, ed: &Entity<Editor>, explicit: bool, cx: &mut Context<Self>) -> bool {
        let Some(asked) = self.asked(ed, cx) else { return false };
        if asked.sort != Sort::Docker && asked.rule.is_none() {
            return false;
        }
        let (head, byte) = {
            let e = ed.read(cx);
            let head = e.buffer.primary().head;
            (head, e.buffer.rope().char_to_byte(head))
        };
        let (root, ed) = (self.root.clone(), ed.clone());
        let task = cx.background_executor().spawn(async move {
            let (offer, start) = offers(&root, &asked.path, asked.sort, &asked.text, byte, asked.rule.as_ref())?;
            Some((offer, asked.text[start..byte].chars().count()))
        });
        cx.spawn(async move |this, cx| {
            let (offer, typed) = task.await.unwrap_or((Offer::Items(Vec::new()), 0));
            let items = match offer {
                Offer::Items(v) => v,
                Offer::AndImages(mut v) => {
                    if let Ok(images) = this.update(cx, |this, cx| this.local_images(cx)) {
                        v.extend(images.await.into_iter().map(|n| completion(n.clone(), n, tr("image").into(), 17, String::new())));
                    }
                    v
                }
            };
            let _ = this.update(cx, |this, cx| {
                let start = head - typed;
                let shown = !items.is_empty() && ed.update(cx, |e, cx| {
                    // The caret may have moved on meanwhile.
                    let now = e.buffer.primary().head;
                    now >= head && now - head < 40 && e.show_key_completion(items, start, cx)
                });
                if explicit && !shown {
                    this.status = tr("No suggestions").into();
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }

    /// A character typed in a configuration file: a list at the beginning of a word.
    pub(super) fn config_typed(&mut self, ed: &Entity<Editor>, c: char, cx: &mut Context<Self>) -> bool {
        let begins = {
            let e = ed.read(cx);
            if e.completion_open() || !e.path.as_deref().is_some_and(is_config_file) {
                return false;
            }
            let (line, col) = e.caret_line_col();
            let text = e.buffer.line(line);
            let before = text.chars().take(col).nth(col.saturating_sub(2)).filter(|_| col > 1);
            match c {
                '"' | '/' | '=' | '$' => true,
                c => (c.is_alphanumeric() || c == '-') && before.is_none_or(|b| !(b.is_alphanumeric() || matches!(b, '-' | '_'))),
            }
        };
        begins && self.config_completion(ed, false, cx)
    }

    /// The documentation of the key or instruction under the mouse or the caret; false when
    /// the file is no configuration file with a known structure.
    pub(super) fn config_doc(&mut self, ed: &Entity<Editor>, mouse: Option<(usize, gpui::Point<gpui::Pixels>)>, cx: &mut Context<Self>) -> bool {
        let Some(asked) = self.asked(ed, cx) else { return false };
        if asked.sort != Sort::Docker && asked.rule.is_none() {
            return false;
        }
        let byte = {
            let e = ed.read(cx);
            e.buffer.rope().char_to_byte(mouse.map_or(e.buffer.primary().head, |m| m.0).min(e.buffer.len_chars()))
        };
        let ed = ed.clone();
        let task = cx.background_executor().spawn(async move { about(asked.sort, &asked.text, byte, asked.rule.as_ref()) });
        cx.spawn(async move |this, cx| {
            let doc = task.await;
            let _ = this.update(cx, |this, cx| match (doc, mouse) {
                (Some(md), mouse) => ed.update(cx, |e, cx| e.show_doc(&md, mouse.map_or(Anchor::Caret, |(pos, at)| Anchor::Mouse(pos, at)), cx)),
                (None, None) => {
                    this.status = tr("No documentation found").into();
                    cx.notify();
                }
                _ => {}
            });
        })
        .detach();
        true
    }

    /// Ctrl+B / Ctrl+Click in a Dockerfile or a Compose file.
    pub(super) fn config_goto(&mut self, ed: &Entity<Editor>, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(asked) = self.asked(ed, cx) else { return false };
        if asked.sort != Sort::Docker && !matches!(asked.rule, Some(Rule::Known(Known::Compose))) {
            return false;
        }
        let byte = {
            let e = ed.read(cx);
            e.buffer.rope().char_to_byte(at.unwrap_or_else(|| e.buffer.primary().head).min(e.buffer.len_chars()))
        };
        let (root, ed) = (self.root.clone(), ed.clone());
        let task = cx.background_executor().spawn(async move {
            let goal = goal(&root, &asked.path, asked.sort, &asked.text, byte, asked.rule.as_ref());
            (goal, asked)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (goal, asked) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let place = |r: &Range<usize>| (pos_of(&asked.text, r.start), pos_of(&asked.text, r.end));
                match goal {
                    Some(Goal::Here(r)) => {
                        let (p, _) = place(&r);
                        this.navigate_to(NavPos { path: asked.path.clone(), line: p.line, col: p.col }, window, cx);
                    }
                    Some(Goal::File(path, line)) => this.navigate_to(NavPos { path, line, col: 0 }, window, cx),
                    Some(Goal::Variable(name)) => this.env_name_goto(name, false, ed, at, window, cx),
                    Some(Goal::Uses(name, uses)) => {
                        let places = uses.iter().map(place).map(|(a, b)| (asked.path.clone(), a.line, a.col..b.col)).collect();
                        this.show_usages(trf("Usages of '{name}'", &[("name", &name)]), places, window, cx);
                    }
                    Some(Goal::Nothing(why)) => this.status = why,
                    // A link in a comment, and the like.
                    None => match ed.read(cx).web_link_at(at.unwrap_or_else(|| ed.read(cx).buffer.primary().head)) {
                        Some(link) => this.open_web_link(&link.url, cx),
                        None => this.status = tr("Cannot find declaration to go to").into(),
                    },
                }
                cx.notify();
            });
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("litebrisk-configs-{name}-Проєкт 1-{}", std::process::id()));
        std::fs::create_dir_all(root.join("app/src")).unwrap();
        std::fs::write(root.join("app/requirements.txt"), "x").unwrap();
        std::fs::write(root.join("app/Dockerfile"), "FROM python:3.12 AS base\nFROM base AS prod\n").unwrap();
        root
    }

    fn texts(d: &[Diagnostic]) -> Vec<&str> {
        d.iter().map(|d| d.message.as_str()).collect()
    }

    #[test]
    fn dockerfile_with_its_context() {
        let root = project("docker");
        let path = root.join("docker/api.Dockerfile");
        let text = "FROM python:3.12\r\nCOPY requirements.txt src/*.py nope.txt ../up /app/\r\n";
        let found = problems(&root, &path, Sort::Docker, text, None);
        assert_eq!(found.iter().filter(|d| d.message.contains("build context")).count(), 4, "{:?}", texts(&found));
        // The build context a Compose file names is looked in too.
        std::fs::write(root.join("compose.yaml"), "services:\n  api:\n    build:\n      context: ./app\n      dockerfile: ../docker/api.Dockerfile\n").unwrap();
        let found = problems(&root, &path, Sort::Docker, text, None);
        assert_eq!(texts(&found), ["'nope.txt' is not in the build context", "Docker does not see files outside the build context"]);
        let at = text.find("requirements").unwrap() + 2;
        assert!(matches!(goal(&root, &path, Sort::Docker, text, at, None), Some(Goal::File(p, 0)) if p.ends_with("app/requirements.txt")));
        let Some((Offer::Items(items), _)) = offers(&root, &path, Sort::Docker, "FROM x:1\nCOPY s", 15, None) else { panic!() };
        assert!(!items.is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn compose_names_and_files() {
        let root = project("compose");
        let path = root.join("compose.yaml");
        let text = "services:\n  api:\n    build:\n      context: ./app\n      target: prod\n    depends_on: [db, gone]\n    image: \"x:${TAG}\"\n  web:\n    build: ./none\n  db:\n    image: postgres:16\n";
        let rule = Rule::Known(Known::Compose);
        let found = problems(&root, &path, Sort::Tree(Format::Yaml), text, Some(&rule));
        assert_eq!(texts(&found), ["'gone' is not in 'services' of this file", "There is no './none' here"]);
        let go = |word: &str| goal(&root, &path, Sort::Tree(Format::Yaml), text, text.find(word).unwrap() + 1, Some(&rule));
        assert!(matches!(go("db, "), Some(Goal::Here(r)) if r.start == text.find("db:").unwrap()));
        assert!(matches!(go("prod"), Some(Goal::File(p, 1)) if p.ends_with("app/Dockerfile")));
        assert!(matches!(go("./app"), Some(Goal::File(p, 0)) if p.ends_with("app/Dockerfile")));
        assert!(matches!(go("TAG"), Some(Goal::Variable(n)) if n == "TAG"));
        assert!(matches!(go("db:"), Some(Goal::Uses(_, u)) if u.len() == 1));
        assert!(matches!(go("gone"), Some(Goal::Nothing(_))));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn schemas_only_from_the_project() {
        let root = Path::new("/p");
        let f = |s: &str| named(root, Path::new("/p/a/b.json"), Format::Json, &format!("{{\"$schema\": \"{s}\", \"x\": 1}}"));
        assert_eq!(f("../s.json#x"), Some(Source::Disk("/p/s.json".into())));
        assert_eq!(f("../../s.json"), None);
        assert_eq!(f("https://json-schema.org/draft-07/schema#"), None);
        assert_eq!(f("https://x.org/s.json"), Some(Source::Web("https://x.org/s.json".into())));
        assert_eq!(f("http://x.org/s.json"), None);
    }

    #[test]
    fn what_a_chosen_item_types() {
        let at = |place, quoted| Caret { path: Vec::new(), place, start: 0, quoted };
        let key = || Place::Key { present: Vec::new(), finished: false };
        let item = |t: &str, types: &[&'static str]| Item { text: t.into(), types: types.to_vec(), ..Default::default() };
        assert_eq!(typed_text(Format::Json, &at(key(), false), &item("name", &["string"])), "\"name\": ");
        assert_eq!(typed_text(Format::Json, &at(key(), true), &item("name", &["string"])), "name");
        assert_eq!(typed_text(Format::Yaml, &at(key(), false), &item("build", &["object"])), "build:");
        assert_eq!(typed_text(Format::Yaml, &at(key(), false), &item("on", &["string"])), "on: ");
        assert_eq!(typed_text(Format::Toml, &at(key(), false), &item("a.b", &[])), "\"a.b\" = ");
        assert_eq!(typed_text(Format::Yaml, &at(Place::Value, false), &item("no", &[])), "\"no\"");
        assert_eq!(typed_text(Format::Yaml, &at(Place::Value, false), &item("on-failure", &[])), "on-failure");
        assert_eq!(typed_text(Format::Toml, &at(Place::Value, false), &item("x", &[])), "\"x\"");
        assert_eq!(typed_text(Format::Json, &at(Place::Value, false), &Item { bare: true, ..item("true", &[]) }), "true");
    }

    #[test]
    fn documentation() {
        let rule = Rule::Known(Known::Compose);
        let text = "services:\n  api:\n    image: x:1\n";
        let doc = about(Sort::Tree(Format::Yaml), text, text.find("image").unwrap(), Some(&rule)).unwrap();
        assert!(doc.starts_with("**image** `"), "{doc}");
        assert!(about(Sort::Docker, "FROM x:1\n", 1, None).unwrap().starts_with("**FROM**"));
        assert_eq!(about(Sort::Tree(Format::Yaml), "a: [", 0, Some(&rule)), None);
    }
}
