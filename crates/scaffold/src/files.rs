//! The files a template writes and the run configurations it comes with.

use crate::{Options, Packages, Template};
use run::{RunConfig, RunFile, RunKind};
use std::path::PathBuf;

/// The project's own files, relative to its folder. Django's come from `startproject`
/// (a step), so they are not here.
pub fn files(o: &Options) -> Vec<(PathBuf, String)> {
    let name = o.name.trim();
    let pkg = o.package();
    let hello = format!("Hello from {name}!");
    let mut out: Vec<(PathBuf, String)> = Vec::new();
    let mut add = |path: &str, text: String| out.push((native(path), text));
    match o.template {
        Template::Python => add("main.py", format!("def main() -> None:\n    print({hello:?})\n\n\nif __name__ == \"__main__\":\n    main()\n")),
        Template::FastApi => {
            add("app/__init__.py", String::new());
            add(
                "app/main.py",
                format!(
                    "from fastapi import FastAPI\n\napp = FastAPI()\n\n\n@app.get(\"/\")\ndef read_root() -> dict[str, str]:\n    return {{\"message\": {hello:?}}}\n\n\n@app.get(\"/items/{{item_id}}\")\ndef read_item(item_id: int, q: str | None = None) -> dict[str, int | str | None]:\n    return {{\"item_id\": item_id, \"q\": q}}\n"
                ),
            );
            add(
                "tests/test_main.py",
                format!(
                    "from fastapi.testclient import TestClient\n\nfrom app.main import app\n\nclient = TestClient(app)\n\n\ndef test_read_root() -> None:\n    response = client.get(\"/\")\n    assert response.status_code == 200\n    assert response.json() == {{\"message\": {hello:?}}}\n\n\ndef test_read_item() -> None:\n    response = client.get(\"/items/5\", params={{\"q\": \"x\"}})\n    assert response.json() == {{\"item_id\": 5, \"q\": \"x\"}}\n"
                ),
            );
        }
        Template::Django => {}
        Template::Flask => {
            add("app.py", format!("from flask import Flask\n\napp = Flask(__name__)\n\n\n@app.get(\"/\")\ndef index() -> str:\n    return {hello:?}\n"));
            add(
                "tests/test_app.py",
                format!("from app import app\n\n\ndef test_index() -> None:\n    response = app.test_client().get(\"/\")\n    assert response.status_code == 200\n    assert response.get_data(as_text=True) == {hello:?}\n"),
            );
        }
        Template::Cli => {
            add(&format!("src/{pkg}/__init__.py"), format!("\"\"\"{name}.\"\"\"\n\n__version__ = \"0.1.0\"\n"));
            add(&format!("src/{pkg}/__main__.py"), "import sys\n\nfrom .cli import main\n\nsys.exit(main())\n".into());
            add(
                &format!("src/{pkg}/cli.py"),
                format!(
                    "import argparse\n\nfrom . import __version__\n\n\ndef main(argv: list[str] | None = None) -> int:\n    parser = argparse.ArgumentParser(prog={dist:?}, description=\"Says hello.\")\n    parser.add_argument(\"name\", nargs=\"?\", default=\"world\", help=\"who to greet\")\n    parser.add_argument(\"--version\", action=\"version\", version=f\"%(prog)s {{__version__}}\")\n    args = parser.parse_args(argv)\n    print(f\"Hello, {{args.name}}!\")\n    return 0\n",
                    dist = o.dist()
                ),
            );
            add(
                "tests/test_cli.py",
                format!("import pytest\n\nfrom {pkg}.cli import main\n\n\ndef test_greets(capsys: pytest.CaptureFixture[str]) -> None:\n    assert main([\"Ada\"]) == 0\n    assert capsys.readouterr().out == \"Hello, Ada!\\n\"\n"),
            );
        }
        Template::Library => {
            add(
                &format!("src/{pkg}/__init__.py"),
                format!("\"\"\"{name}.\"\"\"\n\n__version__ = \"0.1.0\"\n\n\ndef hello(name: str = \"world\") -> str:\n    return f\"Hello, {{name}}!\"\n"),
            );
            add(&format!("src/{pkg}/py.typed"), String::new());
            add(&format!("tests/test_{pkg}.py"), format!("from {pkg} import hello\n\n\ndef test_hello() -> None:\n    assert hello(\"Ada\") == \"Hello, Ada!\"\n"));
        }
        Template::Notebook => add("notebook.ipynb", notebook(name, o.data_packages)),
        Template::Empty => {}
    }
    if o.template != Template::Empty {
        add("pyproject.toml", pyproject(o));
        add("README.md", readme(o));
    }
    if o.git {
        add(".gitignore", gitignore(o.template));
    }
    out
}

pub(crate) fn dependencies(o: &Options) -> Vec<&'static str> {
    match o.template {
        Template::FastApi => vec!["fastapi", "uvicorn"],
        Template::Django if o.django_lts => vec!["django~=5.2.0"],
        Template::Django => vec!["django"],
        Template::Flask => vec!["flask"],
        Template::Notebook if o.data_packages => vec!["ipykernel", "pandas", "matplotlib"],
        Template::Notebook => vec!["ipykernel"],
        Template::Python | Template::Cli | Template::Library | Template::Empty => vec![],
    }
}

pub(crate) fn dev_dependencies(t: Template) -> &'static [&'static str] {
    match t {
        Template::FastApi => &["pytest", "httpx"],
        Template::Flask | Template::Cli | Template::Library => &["pytest"],
        Template::Python | Template::Django | Template::Notebook | Template::Empty => &[],
    }
}

fn toml_list(items: &[&str]) -> String {
    if items.is_empty() {
        return "[]".into();
    }
    let mut s = String::from("[\n");
    for i in items {
        s.push_str(&format!("    {i:?},\n"));
    }
    s.push(']');
    s
}

fn pyproject(o: &Options) -> String {
    let mut s = format!("[project]\nname = {:?}\nversion = \"0.1.0\"\ndescription = \"\"\nreadme = \"README.md\"\n", o.dist());
    if let Some(minor) = o.python.as_ref().and_then(|p| p.minor()) {
        s.push_str(&format!("requires-python = \">={minor}\"\n"));
    }
    s.push_str(&format!("dependencies = {}\n", toml_list(&dependencies(o))));
    let pkg = o.package();
    if o.template == Template::Cli {
        s.push_str(&format!("\n[project.scripts]\n{} = \"{pkg}.cli:main\"\n", o.dist()));
    }
    let dev = dev_dependencies(o.template);
    if !dev.is_empty() {
        s.push_str(&format!("\n[dependency-groups]\ndev = {}\n", toml_list(dev)));
    }
    if o.template.packaged() {
        s.push_str(&format!("\n[build-system]\nrequires = [\"hatchling\"]\nbuild-backend = \"hatchling.build\"\n\n[tool.hatch.build.targets.wheel]\npackages = [\"src/{pkg}\"]\n"));
    } else if !dev.is_empty() {
        // Tests import the project's modules from its root.
        s.push_str("\n[tool.pytest.ini_options]\npythonpath = [\".\"]\n");
    }
    s
}

fn readme(o: &Options) -> String {
    let run = if o.packages == Packages::Uv { "uv run " } else { "" };
    let pkg = o.package();
    let start = match o.template {
        Template::Python => Some(format!("{run}python main.py")),
        Template::FastApi => Some(format!("{run}uvicorn app.main:app --reload")),
        Template::Django => Some(format!("{run}python manage.py runserver")),
        Template::Flask => Some(format!("{run}flask --app app run --debug")),
        Template::Cli => Some(format!("{run}python -m {pkg} --help")),
        Template::Library | Template::Notebook | Template::Empty => None,
    };
    let mut s = format!("# {}\n", o.name.trim());
    if let Some(cmd) = start {
        s.push_str(&format!("\n## Run\n\n```sh\n{cmd}\n```\n"));
    }
    if o.template == Template::Notebook {
        s.push_str("\nOpen `notebook.ipynb` and run its cells.\n");
    }
    let tests = match o.template {
        Template::Django => Some(format!("{run}python manage.py test")),
        t if !dev_dependencies(t).is_empty() => Some(format!("{run}pytest")),
        _ => None,
    };
    if let Some(cmd) = tests {
        s.push_str(&format!("\n## Test\n\n```sh\n{cmd}\n```\n"));
    }
    s
}

fn gitignore(t: Template) -> String {
    let mut s = String::from(
        "__pycache__/\n*.py[cod]\n.venv/\nvenv/\nbuild/\ndist/\n*.egg-info/\n.pytest_cache/\n.ruff_cache/\n.mypy_cache/\n.env\n.litebrisk-ide/\n.idea/\n",
    );
    match t {
        Template::Django => s.push_str("db.sqlite3\nmedia/\n"),
        Template::Notebook => s.push_str(".ipynb_checkpoints/\n"),
        _ => {}
    }
    s
}

fn notebook(name: &str, data: bool) -> String {
    let code = |src: &str| {
        serde_json::json!({ "cell_type": "code", "execution_count": null, "metadata": {}, "outputs": [], "source": lines(src) })
    };
    let mut cells = vec![serde_json::json!({ "cell_type": "markdown", "metadata": {}, "source": lines(&format!("# {name}")) })];
    if data {
        cells.push(code("import matplotlib.pyplot as plt\nimport pandas as pd"));
        cells.push(code("df = pd.DataFrame({\"x\": range(10), \"y\": [x * x for x in range(10)]})\ndf.plot(x=\"x\", y=\"y\")\nplt.show()"));
    } else {
        cells.push(code(&format!("print({:?})", format!("Hello from {name}!"))));
    }
    let nb = serde_json::json!({
        "cells": cells,
        "metadata": {
            "kernelspec": { "display_name": "Python 3", "language": "python", "name": "python3" },
            "language_info": { "name": "python" }
        },
        "nbformat": 4,
        "nbformat_minor": 5
    });
    serde_json::to_string_pretty(&nb).unwrap_or_default() + "\n"
}

/// A notebook cell's source: its lines, each but the last with its `\n`.
fn lines(src: &str) -> Vec<String> {
    let parts: Vec<&str> = src.split('\n').collect();
    let n = parts.len();
    parts.iter().enumerate().map(|(i, l)| if i + 1 < n { format!("{l}\n") } else { l.to_string() }).collect()
}

/// The run configurations, the first one selected. `None` when the template has none.
pub fn run_file(o: &Options) -> Option<RunFile> {
    let cfg = |name: &str, kind: RunKind, target: &str| RunConfig { name: name.into(), kind, target: target.into(), ..Default::default() };
    let tests = || cfg("Tests", RunKind::Pytest, "");
    let configurations = match o.template {
        Template::Python => vec![cfg("main", RunKind::Python, "main.py")],
        Template::FastApi => vec![cfg("FastAPI", RunKind::FastApi, "app.main:app"), tests()],
        Template::Django => vec![cfg("Django Server", RunKind::Django, "manage.py"), cfg("Django Tests", RunKind::DjangoTests, "manage.py")],
        Template::Flask => vec![cfg("Flask", RunKind::Flask, "app"), tests()],
        Template::Cli => vec![RunConfig { module: true, parameters: "Ada".into(), ..cfg(&o.package(), RunKind::Python, &o.package()) }, tests()],
        Template::Library => vec![tests()],
        Template::Notebook | Template::Empty => return None,
    };
    Some(RunFile { selected: configurations.first().map(|c| c.name.clone()), configurations, ..Default::default() })
}

/// The file to open first, relative to the project.
pub fn main_file(o: &Options) -> Option<PathBuf> {
    let pkg = o.package();
    let p = match o.template {
        Template::Python => "main.py".into(),
        Template::FastApi => "app/main.py".into(),
        Template::Django => format!("{pkg}/urls.py"),
        Template::Flask => "app.py".into(),
        Template::Cli => format!("src/{pkg}/cli.py"),
        Template::Library => format!("src/{pkg}/__init__.py"),
        Template::Notebook => "notebook.ipynb".into(),
        Template::Empty => return None,
    };
    Some(native(&p))
}

/// `a/b.py` with the system's separators (the path is shown and handed to the IDE).
fn native(path: &str) -> PathBuf {
    path.split('/').collect()
}
