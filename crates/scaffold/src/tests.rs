use super::*;
use crate::steps::{error_line, parse_uv_pythons};
use std::path::Path;

fn opts(template: Template) -> Options {
    Options {
        template,
        name: "My Project".into(),
        location: std::env::temp_dir(),
        python: Some(Python::Installed { path: "python".into(), version: "3.13.1".into() }),
        packages: Packages::Venv,
        git: true,
        github: None,
        django_lts: false,
        data_packages: false,
    }
}

fn file<'a>(all: &'a [(PathBuf, String)], name: &str) -> Option<&'a str> {
    all.iter().find(|(p, _)| p == Path::new(name)).map(|(_, t)| t.as_str())
}

#[test]
fn names() {
    assert_eq!(package_name("My Project"), "my_project");
    assert_eq!(package_name("my-project.v2"), "my_project_v2");
    assert_eq!(package_name("2048"), "app_2048");
    assert_eq!(package_name("---"), "app");
    assert_eq!(opts(Template::Python).dist(), "my-project");
    let dir = std::env::temp_dir();
    assert!(name_problem("", &dir).is_some());
    assert!(name_problem("a:b", &dir).is_some());
    assert!(name_problem("x", Path::new("relative")).is_some());
    let taken = dir.join(format!("litebrisk-scaffold-{}", std::process::id()));
    std::fs::create_dir_all(&taken).unwrap();
    assert_eq!(name_problem(taken.file_name().unwrap().to_str().unwrap(), &dir), Some(tr("This folder already exists")));
    let _ = std::fs::remove_dir(&taken);
    assert_eq!(name_problem("fresh-name-that-is-not-there", &dir), None);
}

#[test]
fn python_minor() {
    assert_eq!(Python::Uv("3.12".into()).minor().as_deref(), Some("3.12"));
    assert_eq!(Python::Installed { path: "p".into(), version: "3.9.18".into() }.minor().as_deref(), Some("3.9"));
    assert_eq!(Python::Installed { path: "p".into(), version: String::new() }.minor(), None);
}

#[test]
fn fastapi_files() {
    let f = files(&opts(Template::FastApi));
    let py = file(&f, "pyproject.toml").unwrap();
    assert!(py.contains("name = \"my-project\""));
    assert!(py.contains("requires-python = \">=3.13\""));
    assert!(py.contains("dependencies = [\n    \"fastapi\",\n    \"uvicorn\",\n]"));
    assert!(py.contains("[dependency-groups]\ndev = [\n    \"pytest\",\n    \"httpx\",\n]"));
    assert!(py.contains("pythonpath = [\".\"]"), "tests import app from the root");
    assert!(file(&f, "app/main.py").unwrap().contains("\"Hello from My Project!\""));
    assert!(file(&f, "tests/test_main.py").unwrap().contains("from app.main import app"));
    assert!(file(&f, ".gitignore").unwrap().contains(".venv/"));
    assert!(file(&f, "README.md").unwrap().contains("uvicorn app.main:app --reload"));
}

#[test]
fn packaged_templates_use_src() {
    let f = files(&opts(Template::Cli));
    assert!(file(&f, "src/my_project/cli.py").unwrap().contains("prog=\"my-project\""));
    assert!(file(&f, "src/my_project/__main__.py").is_some());
    let py = file(&f, "pyproject.toml").unwrap();
    assert!(py.contains("[project.scripts]\nmy-project = \"my_project.cli:main\""));
    assert!(py.contains("packages = [\"src/my_project\"]"));
    assert!(!py.contains("pythonpath"));
    let lib = files(&opts(Template::Library));
    assert!(file(&lib, "tests/test_my_project.py").unwrap().contains("from my_project import hello"));
    assert!(file(&lib, "src/my_project/py.typed").is_some());
}

#[test]
fn other_templates() {
    let mut o = opts(Template::Django);
    o.django_lts = true;
    let f = files(&o);
    assert!(file(&f, "pyproject.toml").unwrap().contains("\"django~=5.2.0\""));
    assert!(file(&f, ".gitignore").unwrap().contains("db.sqlite3"));
    assert!(file(&f, "manage.py").is_none(), "startproject writes Django's files");
    let mut nb = opts(Template::Notebook);
    nb.data_packages = true;
    let f = files(&nb);
    let v: serde_json::Value = serde_json::from_str(file(&f, "notebook.ipynb").unwrap()).unwrap();
    assert_eq!(v["nbformat"], 4);
    assert_eq!(v["cells"].as_array().unwrap().len(), 3);
    assert!(file(&f, "pyproject.toml").unwrap().contains("\"matplotlib\""));
    let mut empty = opts(Template::Empty);
    empty.git = false;
    assert!(files(&empty).is_empty());
    let py = files(&opts(Template::Python));
    assert!(file(&py, "main.py").unwrap().contains("print(\"Hello from My Project!\")"));
    assert!(file(&py, "pyproject.toml").unwrap().contains("dependencies = []"));
    assert!(!file(&py, "pyproject.toml").unwrap().contains("dependency-groups"));
}

#[test]
fn readme_follows_the_package_manager() {
    let mut o = opts(Template::Flask);
    o.packages = Packages::Uv;
    let r = file(&files(&o), "README.md").unwrap().to_string();
    assert!(r.contains("uv run flask --app app run --debug"));
    assert!(r.contains("uv run pytest"));
}

#[test]
fn run_configurations() {
    let f = run_file(&opts(Template::FastApi)).unwrap();
    assert_eq!(f.selected.as_deref(), Some("FastAPI"));
    assert_eq!((f.configurations[0].kind, f.configurations[0].target.as_str()), (run::RunKind::FastApi, "app.main:app"));
    assert_eq!(f.configurations[1].kind, run::RunKind::Pytest);
    let cli = run_file(&opts(Template::Cli)).unwrap();
    assert!(cli.configurations[0].module);
    assert_eq!(cli.configurations[0].target, "my_project");
    assert!(run_file(&opts(Template::Notebook)).is_none());
    assert_eq!(main_file(&opts(Template::Django)), Some(PathBuf::from("my_project/urls.py")));
}

#[test]
fn step_lists() {
    let mut o = opts(Template::FastApi);
    assert_eq!(steps(&o), [Step::Folder, Step::Files, Step::Environment, Step::Packages, Step::Git]);
    o.packages = Packages::Uv;
    o.github = Some(true);
    assert_eq!(steps(&o), [Step::Folder, Step::Files, Step::Environment, Step::Git, Step::GitHub]);
    o.packages = Packages::None;
    o.git = false;
    assert_eq!(steps(&o), [Step::Folder, Step::Files]);
    let mut d = opts(Template::Django);
    d.git = false;
    assert_eq!(steps(&d), [Step::Folder, Step::Files, Step::Environment, Step::Packages, Step::Django]);
    // Nothing to install for a script.
    assert_eq!(steps(&opts(Template::Python)), [Step::Folder, Step::Files, Step::Environment, Step::Git]);
    assert!(Step::Packages.title(&opts(Template::Cli)).contains("-e, ., pytest"));
}

#[test]
fn uv_python_list() {
    let json = r#"[
        {"key":"cpython-3.14.0a3-windows-x86_64-none","version":"3.14.0a3","version_parts":{"major":3,"minor":14,"patch":0},"implementation":"cpython","variant":"default","path":null},
        {"key":"cpython-3.13.1+freethreaded-windows-x86_64-none","version":"3.13.1","version_parts":{"major":3,"minor":13,"patch":1},"implementation":"cpython","variant":"freethreaded","path":null},
        {"key":"cpython-3.12.8-windows-x86_64-none","version":"3.12.8","version_parts":{"major":3,"minor":12,"patch":8},"implementation":"cpython","variant":"default","path":"C:/p.exe"},
        {"key":"cpython-3.13.1-windows-x86_64-none","version":"3.13.1","version_parts":{"major":3,"minor":13,"patch":1},"implementation":"cpython","variant":"default","path":null},
        {"key":"cpython-3.13.0-windows-x86_64-none","version":"3.13.0","version_parts":{"major":3,"minor":13,"patch":0},"implementation":"cpython","path":null},
        {"key":"pypy-3.10.14-windows-x86_64-none","version":"3.10.14","version_parts":{"major":3,"minor":10,"patch":14},"implementation":"pypy","variant":"default","path":null}
    ]"#;
    assert_eq!(parse_uv_pythons(json), ["3.13", "3.12"]);
    assert!(parse_uv_pythons("not json").is_empty());
}

#[test]
fn errors_name_the_problem() {
    assert_eq!(error_line("Collecting x\nERROR: No matching distribution found for x\n", ""), "ERROR: No matching distribution found for x");
    assert_eq!(error_line("", "last words\n"), "last words");
}
