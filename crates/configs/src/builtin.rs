//! Descriptions of well-known files, written for this project from the public documentation of
//! each format: the keys people use, their types, and a line about each. They are kept in a
//! short text form (`builtin/*.txt`) and become a JSON Schema when first needed.
//!
//! ```text
//! root!                      a map; `!`: other keys are a mistake
//!   name!: str | A text.     a key; `!`: it has to be there
//!   x-*: any                 all keys that begin with `x-`
//! def Name = TYPE            a name for a type, or for a map as above
//! ```
//! Types: `str`, `text` (any plain value), `int`, `num`, `bool`, `null`, `any`, `[T]` a list,
//! `{T}` a map, `=a/b` one of these, `~a/b` a string such as these (`;` separates when a value
//! has a `/`), `^re` a string of this form, the name of a `def`, and `T or T`.

use crate::schema::Schema;
use serde_json::{json, Map, Value as Json};
use std::sync::OnceLock;

/// A file whose keys are described here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Known {
    Compose,
    Workflow,
    Pyproject,
    Package,
    PreCommit,
}

impl Known {
    /// By the file's path, `/` between its parts.
    pub fn of(path: &str) -> Option<Known> {
        let name = path.rsplit('/').next()?.to_ascii_lowercase();
        let yaml = name.ends_with(".yml") || name.ends_with(".yaml");
        let mut folders = path.rsplit('/').skip(1);
        Some(match name.as_str() {
            "pyproject.toml" => Known::Pyproject,
            "package.json" => Known::Package,
            ".pre-commit-config.yaml" | ".pre-commit-config.yml" => Known::PreCommit,
            n if yaml && (n.starts_with("compose") || n.starts_with("docker-compose")) => Known::Compose,
            _ if yaml && folders.next() == Some("workflows") && folders.next() == Some(".github") => Known::Workflow,
            _ => return None,
        })
    }

    /// The name shown for it.
    pub fn title(self) -> &'static str {
        match self {
            Known::Compose => "Compose file",
            Known::Workflow => "GitHub Workflow",
            Known::Pyproject => "pyproject.toml",
            Known::Package => "package.json",
            Known::PreCommit => "pre-commit",
        }
    }

    pub fn schema(self) -> &'static Schema {
        static ALL: [OnceLock<Schema>; 5] = [const { OnceLock::new() }; 5];
        let text = match self {
            Known::Compose => include_str!("builtin/compose.txt"),
            Known::Workflow => include_str!("builtin/workflow.txt"),
            Known::Pyproject => include_str!("builtin/pyproject.txt"),
            Known::Package => include_str!("builtin/package.txt"),
            Known::PreCommit => include_str!("builtin/precommit.txt"),
        };
        ALL[self as usize].get_or_init(|| read(text))
    }
}

/// The descriptions are part of the program: a mistake in one is a mistake in the code, and
/// the tests read them all.
fn read(text: &str) -> Schema {
    let mut root = Json::Null;
    let mut defs = Map::new();
    let mut lines = text.lines().filter(|l| !l.trim().is_empty()).peekable();
    while let Some(l) = lines.next() {
        if let Some(rest) = l.strip_prefix("def ").and_then(|r| r.split_once(" = ")) {
            defs.insert(rest.0.to_string(), type_of(rest.1));
            continue;
        }
        let Some(head) = l.strip_prefix("def ").or_else(|| l.starts_with("root").then_some(l)) else { continue };
        let mut body = Vec::new();
        while let Some(k) = lines.next_if(|k| k.starts_with("  ")) {
            body.push(k.trim());
        }
        let (name, closed) = head.strip_suffix('!').map_or((head, false), |n| (n, true));
        let map = map_of(&body, closed);
        if name == "root" {
            root = map;
        } else {
            defs.insert(name.to_string(), map);
        }
    }
    root["$defs"] = Json::Object(defs);
    Schema::new(root).expect("a description has a root")
}

fn map_of(lines: &[&str], closed: bool) -> Json {
    let (mut props, mut patterns, mut required) = (Map::new(), Map::new(), Vec::new());
    for l in lines {
        let (key, rest) = l.split_once(": ").expect("a key and its type");
        let (types, doc) = rest.split_once(" | ").unwrap_or((rest, ""));
        let mut s = type_of(types);
        if let Some(doc) = doc.strip_suffix(" @deprecated") {
            s["deprecated"] = true.into();
            s["description"] = doc.into();
        } else if !doc.is_empty() {
            s["description"] = doc.into();
        }
        let name = key.strip_suffix('!').unwrap_or(key);
        if name != key {
            required.push(name);
        }
        match name.strip_suffix('*') {
            Some(p) => patterns.insert(format!("^{p}"), s),
            None => props.insert(name.to_string(), s),
        };
    }
    json!({"type": "object", "properties": props, "patternProperties": patterns, "required": required, "additionalProperties": !closed})
}

fn type_of(s: &str) -> Json {
    let mut rest = s.trim();
    let mut all = Vec::new();
    loop {
        let (one, left) = one_type(rest);
        all.push(one);
        match left.strip_prefix(" or ") {
            Some(l) => rest = l,
            None => break,
        }
    }
    if all.len() == 1 {
        return all.remove(0);
    }
    json!({ "anyOf": all })
}

/// The type at the start of `s`, and what follows it.
fn one_type(s: &str) -> (Json, &str) {
    let inside = |open: char, close: char| {
        let mut depth = 0;
        let end = s
            .char_indices()
            .find(|&(_, c)| {
                depth += i32::from(c == open) - i32::from(c == close);
                depth == 0
            })
            .map_or(s.len(), |(i, _)| i);
        (type_of(&s[1..end]), &s[(end + 1).min(s.len())..])
    };
    if s.starts_with('[') {
        let (t, rest) = inside('[', ']');
        return (json!({"type": "array", "items": t}), rest);
    }
    if s.starts_with('{') {
        let (t, rest) = inside('{', '}');
        return (json!({"type": "object", "additionalProperties": t}), rest);
    }
    let end = s.find([' ', ']', '}']).unwrap_or(s.len());
    let (word, rest) = s.split_at(end);
    let list = |w: &str| w.split(if w.contains(';') { ';' } else { '/' }).map(str::to_string).collect::<Vec<_>>();
    let t = match word {
        "str" => json!({"type": "string"}),
        "text" => json!({"type": ["string", "number", "boolean", "null"]}),
        "int" => json!({"type": "integer"}),
        "num" => json!({"type": "number"}),
        "bool" => json!({"type": "boolean"}),
        "null" => json!({"type": "null"}),
        "any" => json!({}),
        w if w.starts_with('^') => json!({"type": "string", "pattern": w}),
        w => match (w.strip_prefix('='), w.strip_prefix('~')) {
            (Some(v), _) => json!({"type": "string", "enum": list(v)}),
            (_, Some(v)) => json!({"type": "string", "examples": list(v)}),
            _ => json!({"$ref": format!("#/$defs/{w}")}),
        },
    };
    (t, rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::What;
    use crate::tree::{parse, Format};

    const ALL: [(Known, &str); 5] = [
        (Known::Compose, include_str!("builtin/compose.txt")),
        (Known::Workflow, include_str!("builtin/workflow.txt")),
        (Known::Pyproject, include_str!("builtin/pyproject.txt")),
        (Known::Package, include_str!("builtin/package.txt")),
        (Known::PreCommit, include_str!("builtin/precommit.txt")),
    ];

    fn check(known: Known, format: Format, text: &str) -> Vec<(String, What)> {
        let n = parse(format, text).expect("the sample is valid");
        known.schema().check(&n).into_iter().map(|p| (text[p.range].lines().next().unwrap_or_default().to_string(), p.what)).collect()
    }

    #[test]
    fn descriptions_are_whole() {
        for (known, text) in ALL {
            // Every name is defined, and every definition used.
            let words: Vec<&str> = text.split(|c: char| !c.is_ascii_alphanumeric()).collect();
            for l in text.lines() {
                assert!(l.chars().take_while(|c| *c == ' ').count() % 2 == 0 && !l.ends_with(' '), "{known:?}: {l}");
                let types = l.split(" | ").next().unwrap_or_default();
                let types = types.split_once(": ").or_else(|| types.split_once(" = ")).map_or("", |t| t.1);
                for w in types.split([' ', '[', ']', '{', '}']).filter(|w| w.starts_with(|c: char| c.is_ascii_uppercase())) {
                    let def = |l: &str| l.strip_prefix("def ").is_some_and(|d| d.split([' ', '!']).next() == Some(w));
                    assert!(text.lines().any(def), "{known:?}: {w} is not defined");
                }
                if let Some(d) = l.strip_prefix("def ") {
                    let name = d.split([' ', '!']).next().unwrap_or_default();
                    assert!(words.iter().filter(|w| **w == name).count() > 1, "{known:?}: {name} is not used");
                }
            }
            assert!(!known.schema().complete(&crate::caret::Caret {
                path: vec![],
                place: crate::caret::Place::Key { present: vec![], finished: false },
                start: 0,
                quoted: false
            }).is_empty());
        }
    }

    #[test]
    fn files_by_name() {
        for (path, known) in [
            ("C:/p/compose.yaml", Some(Known::Compose)),
            ("docker-compose.prod.YML", Some(Known::Compose)),
            ("/p/.github/workflows/ci.yml", Some(Known::Workflow)),
            ("/p/workflows/ci.yml", None),
            ("a/pyproject.toml", Some(Known::Pyproject)),
            ("package.json", Some(Known::Package)),
            ("package-lock.json", None),
            (".pre-commit-config.yaml", Some(Known::PreCommit)),
            ("", None),
        ] {
            assert_eq!(Known::of(path), known, "{path}");
        }
    }

    #[test]
    fn real_files_pass() {
        let compose = "x-env: &env\n  A: 1\nservices:\n  web:\n    <<: *env\n    build:\n      context: .\n      target: dev\n    image: app:1\n    ports: [\"8000:80\", 9000, {target: 1, published: \"2\"}]\n    environment:\n      A: 1\n      B:\n    env_file:\n      - .env\n      - path: x.env\n        required: false\n    volumes:\n      - .:/app\n      - type: bind\n        source: .\n        target: /x\n    depends_on:\n      db:\n        condition: service_healthy\n    restart: unless-stopped\n    healthcheck:\n      test: [\"CMD\", \"true\"]\n      interval: 10s\n    deploy:\n      replicas: 2\n      resources:\n        limits:\n          cpus: \"0.5\"\n    networks: {back: }\n    command: ${CMD}\n  db:\n    image: postgres:16\n    restart: on-failure:3\nvolumes:\n  data:\nnetworks:\n  back:\n    driver: bridge\n  out:\n    external: true\n";
        assert_eq!(check(Known::Compose, Format::Yaml, compose), vec![]);
        let flow = "name: CI\non:\n  push:\n    branches: [main]\n  pull_request:\n  schedule:\n    - cron: '0 6 * * 1'\npermissions:\n  contents: read\nenv:\n  A: 1\njobs:\n  test:\n    runs-on: ${{ matrix.os }}\n    strategy:\n      fail-fast: false\n      matrix:\n        os: [ubuntu-latest]\n        python: [3.12]\n    steps:\n      - uses: actions/checkout@v4\n        with: {fetch-depth: 0}\n      - name: T\n        if: always()\n        run: |\n          echo hi\n        shell: bash\n  call:\n    uses: ./.github/workflows/x.yml\n    secrets: inherit\n";
        assert_eq!(check(Known::Workflow, Format::Yaml, flow), vec![]);
        assert_eq!(check(Known::Workflow, Format::Yaml, "on: [push, pull_request]\njobs: {}\n"), vec![]);
        let py = "[build-system]\nrequires = [\"hatchling\"]\nbuild-backend = \"hatchling.build\"\n[project]\nname = \"a\"\ndynamic = [\"version\"]\nauthors = [{name = \"x\"}]\nlicense = \"MIT\"\ndependencies = []\n[project.optional-dependencies]\ndev = [\"x\"]\n[dependency-groups]\ndev = [\"x\", {include-group = \"y\"}]\n[tool.ruff]\nline-length = 100\n[tool.ruff.lint]\nselect = [\"E\"]\n[tool.pytest.ini_options]\naddopts = \"-q\"\n[tool.own.thing]\nx = 1\n[[tool.mypy.overrides]]\nmodule = \"x\"\n";
        assert_eq!(check(Known::Pyproject, Format::Toml, py), vec![]);
        let package = "{\"name\": \"a\", \"version\": \"1.0.0\", \"scripts\": {\"dev\": \"vite\"}, \"jest\": {}, \"type\": \"module\", \"bin\": {\"a\": \"b\"}}";
        assert_eq!(check(Known::Package, Format::Json, package), vec![]);
        let hooks = "repos:\n  - repo: https://github.com/x/y\n    rev: v1\n    hooks:\n      - id: a\n        args: [--fix]\n  - repo: local\n    hooks:\n      - id: b\n        name: b\n        entry: b\n        language: system\n        stages: [pre-push]\n";
        assert_eq!(check(Known::PreCommit, Format::Yaml, hooks), vec![]);
    }

    #[test]
    fn mistakes_are_found() {
        let of = |known, format, text| check(known, format, text).into_iter().map(|(at, w)| (at, format!("{w:?}").split(['(', '{']).next().unwrap_or_default().to_string())).collect::<Vec<_>>();
        assert_eq!(
            of(Known::Compose, Format::Yaml, "version: 3.8\nservices:\n  a:\n    imagee: x\n    restart: 5\n    depends_on: {b: {condition: ready}}\n"),
            [("version".into(), "Deprecated".into()), ("imagee".into(), "UnknownKey".into()), ("5".into(), "Type".into()), ("ready".into(), "Values".into())]
        );
        assert_eq!(of(Known::Compose, Format::Yaml, "services:\n  a: {restart: sometimes}\n  b: {restart: on-failure:5}\n"), [("sometimes".into(), "Values".into())]);
        assert_eq!(
            of(Known::Workflow, Format::Yaml, "on: pusch\njobs:\n  a:\n    step: []\n    permissions: {contents: wright}\n"),
            [("pusch".into(), "Values".into()), ("step".into(), "UnknownKey".into()), ("wright".into(), "Values".into())]
        );
        assert_eq!(
            of(Known::Pyproject, Format::Toml, "[project]\nversions = \"1\"\nname = 3\n[tool.ruff]\nline-length = \"9\"\n"),
            [("versions".into(), "UnknownKey".into()), ("3".into(), "Type".into()), ("\"9\"".into(), "Type".into())]
        );
        assert_eq!(of(Known::Package, Format::Json, "{\"type\": \"esm\"}"), [("\"esm\"".into(), "Values".into())]);
        assert_eq!(of(Known::PreCommit, Format::Yaml, "repos:\n  - repo: x\n"), [("repo: x".into(), "MissingKey".into())]);
    }
}
