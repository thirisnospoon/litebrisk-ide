//! What a workflow file says: its jobs and what they need, a matrix, and the inputs a run
//! that is started by hand asks for.

use crate::yaml::Yaml;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Definition {
    pub name: Option<String>,
    /// The 0-based line the workflow's own mark stands at: `name:`, or the first key.
    pub line: usize,
    pub jobs: Vec<JobDef>,
    /// The form of a run by hand; None when the workflow has no `workflow_dispatch`.
    pub inputs: Option<Vec<Input>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JobDef {
    pub id: String,
    /// The name as written, `${{ }}` parts included; the id when there is none.
    pub name: String,
    pub line: usize,
    pub needs: Vec<String>,
    pub matrix: bool,
    /// Its jobs come from another workflow.
    pub reusable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Input {
    pub name: String,
    pub description: String,
    pub required: bool,
    pub default: String,
    pub kind: InputKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum InputKind {
    #[default]
    Text,
    Number,
    Bool,
    Choice(Vec<String>),
}

/// Whether the path, relative to the repository with `/`, is a workflow's.
pub fn is_workflow(rel: &str) -> bool {
    rel.strip_prefix(".github/workflows/").is_some_and(|n| !n.contains('/') && (n.ends_with(".yml") || n.ends_with(".yaml")))
}

/// The path in its repository of a workflow's file, by the folders it is in.
pub fn of_path(p: &std::path::Path) -> Option<String> {
    let p = p.to_string_lossy().replace('\\', "/");
    let rel = &p[p.rfind("/.github/workflows/")? + 1..];
    is_workflow(rel).then(|| rel.to_string())
}

impl Definition {
    pub fn parse(text: &str) -> Definition {
        let y = Yaml::parse(text);
        let name = y.get("name").and_then(Yaml::text).map(str::to_string);
        let line = y.entry("name").or(y.entries().first()).map_or(0, |e| e.line);
        let jobs = y.get("jobs").map(Yaml::entries).unwrap_or_default().iter().map(|e| job(&e.key, e.line, &e.value)).collect();
        let on = y.get("on");
        let by_hand = on.is_some_and(|on| on.texts().iter().any(|t| t == "workflow_dispatch") || on.entry("workflow_dispatch").is_some());
        let inputs = by_hand.then(|| {
            let inputs = on.and_then(|o| o.get("workflow_dispatch")).and_then(|d| d.get("inputs"));
            inputs.map(Yaml::entries).unwrap_or_default().iter().map(|e| input(&e.key, &e.value)).collect()
        });
        Definition { name, line, jobs, inputs }
    }
}

fn job(id: &str, line: usize, y: &Yaml) -> JobDef {
    let text = |k: &str| y.get(k).and_then(Yaml::text);
    JobDef {
        id: id.into(),
        name: text("name").unwrap_or(id).into(),
        line,
        needs: y.get("needs").map(Yaml::texts).unwrap_or_default(),
        matrix: y.get("strategy").and_then(|s| s.get("matrix")).is_some(),
        reusable: text("uses").is_some(),
    }
}

fn input(name: &str, y: &Yaml) -> Input {
    let text = |k: &str| y.get(k).and_then(Yaml::text).unwrap_or_default().to_string();
    let default = text("default");
    let kind = match text("type").as_str() {
        "boolean" => InputKind::Bool,
        "number" => InputKind::Number,
        "choice" => InputKind::Choice(y.get("options").map(Yaml::texts).unwrap_or_default()),
        _ => InputKind::Text,
    };
    // What the form shows is what is sent: a choice begins with its first value.
    let default = match &kind {
        InputKind::Bool if default != "true" => "false".into(),
        InputKind::Choice(o) if !o.contains(&default) => o.first().cloned().unwrap_or_default(),
        _ => default,
    };
    Input { name: name.into(), description: text("description"), required: text("required") == "true", default, kind }
}

impl Input {
    /// What is wrong with `value`; None when it can be sent.
    pub fn problem(&self, value: &str) -> Option<&'static str> {
        if self.required && value.trim().is_empty() {
            return Some(i18n::mark("Needs a value"));
        }
        let number = self.kind == InputKind::Number && !value.trim().is_empty();
        (number && value.trim().parse::<f64>().is_err()).then(|| i18n::mark("Not a number"))
    }
}

/// Whether a job of the run called `name` is one that `pattern` (a name with `${{ }}` parts)
/// makes. A matrix job without such parts gets its values in brackets: `test (3.12, linux)`.
pub fn name_fits(pattern: &str, name: &str, matrix: bool) -> bool {
    if !pattern.contains("${{") {
        return name == pattern || (matrix && name.strip_prefix(pattern).is_some_and(|r| r.starts_with(" (") && r.ends_with(')')));
    }
    let mut parts = Vec::new();
    let mut rest = pattern;
    while let Some(at) = rest.find("${{") {
        parts.push(&rest[..at]);
        rest = rest[at..].split_once("}}").map_or("", |r| r.1);
    }
    let (first, last) = (parts.remove(0), rest);
    let Some(mut middle) = name.strip_prefix(first).and_then(|n| n.strip_suffix(last)) else { return false };
    for p in parts {
        let Some(at) = middle.find(p) else { return false };
        middle = &middle[at + p.len()..];
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const CI: &str = "\
# Checks
name: CI
on:
  push:
  workflow_dispatch:
    inputs:
      level:
        description: How much to log
        type: choice
        options: [info, debug]
      dry:
        type: boolean
        default: true
      count: {type: number, required: true}
      tag:
        description: 'Tag: to build'
jobs:
  lint:
    runs-on: ubuntu-latest
  test:
    name: Test ${{ matrix.python }}
    needs: lint
    strategy:
      matrix:
        python: ['3.12', '3.13']
  ship:
    needs: [lint, test]
    uses: ./.github/workflows/ship.yml
";

    #[test]
    fn definition() {
        let d = Definition::parse(CI);
        assert_eq!((d.name.as_deref(), d.line), (Some("CI"), 1));
        assert_eq!(d.jobs.iter().map(|j| (j.id.as_str(), j.needs.len(), j.matrix, j.reusable)).collect::<Vec<_>>(), [
            ("lint", 0, false, false),
            ("test", 1, true, false),
            ("ship", 2, false, true)
        ]);
        assert_eq!(d.jobs[1].name, "Test ${{ matrix.python }}");
        assert_eq!(d.jobs[0].line, 17);
        let i = d.inputs.unwrap();
        assert_eq!((i[0].kind.clone(), i[0].default.as_str()), (InputKind::Choice(vec!["info".into(), "debug".into()]), "info"));
        assert_eq!((i[1].kind.clone(), i[1].default.as_str()), (InputKind::Bool, "true"));
        assert_eq!((i[2].problem(""), i[2].problem("x"), i[2].problem(" 3 ")), (Some("Needs a value"), Some("Not a number"), None));
        assert_eq!((i[3].description.as_str(), i[3].problem("")), ("Tag: to build", None));
    }

    #[test]
    fn started_by() {
        assert_eq!(Definition::parse("on: push\njobs: {a: {}}").inputs, None);
        assert_eq!(Definition::parse("on: workflow_dispatch").inputs, Some(vec![]));
        assert_eq!(Definition::parse("on: [push, workflow_dispatch]").inputs, Some(vec![]));
        assert_eq!(Definition::parse("on:\n  workflow_dispatch:\n  push:").inputs, Some(vec![]));
        assert_eq!(Definition::parse(""), Definition::default());
        assert_eq!(of_path(std::path::Path::new("C:\\a\\.github\\workflows\\ci.yml")).as_deref(), Some(".github/workflows/ci.yml"));
        assert_eq!(of_path(std::path::Path::new("/a/ci.yml")), None);
        assert!(is_workflow(".github/workflows/ci.yml") && !is_workflow(".github/workflows/a/ci.yml") && !is_workflow("ci.yml"));
    }

    #[test]
    fn names() {
        assert!(name_fits("lint", "lint", false));
        assert!(!name_fits("lint", "lint (1)", false));
        assert!(name_fits("test", "test (3.12, linux)", true));
        assert!(!name_fits("test", "tests (3)", true));
        assert!(name_fits("Test ${{ matrix.a }} on ${{ matrix.b }}", "Test 3.12 on linux", true));
        assert!(!name_fits("Test ${{ matrix.a }} on ${{ matrix.b }}", "Test 3.12", true));
        assert!(name_fits("${{ matrix.a }}", "anything", true));
        assert!(name_fits("a ${{ broken", "a b", true));
    }
}
