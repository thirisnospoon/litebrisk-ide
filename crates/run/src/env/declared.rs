//! The packages a project declares in its requirements files and `pyproject.toml`, and taking
//! one out or adding one by changing only its own text: comments, order, line endings and the
//! way versions are written stay.

use super::installed;
use super::packages::normalize;
use super::versions::toml_strings;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// One declared package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declared {
    /// As written.
    pub name: String,
    /// The requirement (`requests[socks]>=2`), or a Poetry entry's key and value.
    pub spec: String,
    /// The bytes [`remove`] works from: the name in a requirements file, the string without
    /// its quotes in a list, the key in a Poetry table.
    pub range: Range<usize>,
    form: Form,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Line,
    /// A string in a TOML list.
    Item,
    /// A key of a TOML table.
    Key,
}

/// Where a dependency of `pyproject.toml` is.
fn list_section(section: &str, key: &str) -> bool {
    match section {
        "project" => key == "dependencies",
        "project.optional-dependencies" | "dependency-groups" => true,
        "tool.uv" => key == "dev-dependencies",
        _ => false,
    }
}

fn poetry_table(section: &str) -> bool {
    matches!(section, "tool.poetry.dependencies" | "tool.poetry.dev-dependencies")
        || section.strip_prefix("tool.poetry.group.").is_some_and(|r| r.ends_with(".dependencies"))
}

/// The line `[section]` names, unless the line belongs to a list.
fn header(body: &str) -> Option<&str> {
    body.strip_prefix('[').map(|_| body.trim_matches(['[', ']']).trim())
}

/// The packages declared in `text`, the text of `path`. What a build needs
/// (`[build-system]`) is not among them.
pub fn declared(path: &Path, text: &str) -> Vec<Declared> {
    if installed::is_requirements_file(path) || path.extension().is_some_and(|e| e == "txt") {
        return installed::requirements(text).into_iter().map(|r| Declared { name: r.name, spec: r.spec, range: r.range, form: Form::Line }).collect();
    }
    let mut out = Vec::new();
    let mut section = "";
    let mut in_list = false;
    let mut at = 0;
    for raw in text.split_inclusive('\n') {
        let start = at;
        at += raw.len();
        let (strings, line) = toml_strings(raw.trim_end_matches(['\n', '\r']));
        let body = line.trim();
        if !in_list {
            if let Some(s) = header(body) {
                section = s;
                continue;
            }
            let Some((key, value)) = body.split_once('=') else { continue };
            let key = key.trim().trim_matches(['"', '\'']);
            if poetry_table(section) {
                if key != "python" && !key.is_empty() {
                    let from = start + line.find(key).unwrap_or(0);
                    out.push(Declared { name: key.into(), spec: body.into(), range: from..from + key.len(), form: Form::Key });
                }
                continue;
            }
            in_list = list_section(section, key) && value.trim_start().starts_with('[');
        }
        if !in_list {
            continue;
        }
        for (r, _) in strings.iter().filter(|(_, depth)| *depth == 0) {
            let spec = &line[r.clone()];
            let name: String = spec.trim_start().chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')).collect();
            if !name.is_empty() {
                out.push(Declared { name, spec: spec.trim().into(), range: start + r.start..start + r.end, form: Form::Item });
            }
        }
        let after = strings.last().map_or(0, |(r, _)| r.end + 1);
        in_list = !line[after..].contains(']');
    }
    out
}

/// The line around byte `at`, with its line ending.
fn line_around(text: &str, at: usize) -> Range<usize> {
    let from = text[..at].rfind('\n').map_or(0, |i| i + 1);
    from..text[at..].find('\n').map_or(text.len(), |i| at + i + 1)
}

/// The bytes to delete so that `d` is no longer declared: its line with a comment after it
/// and the lines that continue it, or its string and one comma. `None` when it cannot be cut
/// out on its own.
pub fn remove(text: &str, d: &Declared) -> Option<Range<usize>> {
    let mut line = line_around(text, d.range.start);
    match d.form {
        Form::Line => {
            // `name==1 \` with its hashes below.
            while text[line.clone()].trim_end().ends_with('\\') && line.end < text.len() {
                line.end = line_around(text, line.end).end;
            }
            Some(line)
        }
        Form::Key => {
            // A value that goes on below.
            let (_, body) = toml_strings(text[line.clone()].trim_end());
            (body.matches(['{', '[']).count() == body.matches(['}', ']']).count()).then_some(line)
        }
        Form::Item => {
            let (mut from, mut to) = (d.range.start - 1, d.range.end + 1);
            let gap = |s: &str| s.len() - s.trim_start_matches([' ', '\t']).len();
            let after = to + gap(&text[to..line.end]);
            if text[after..].starts_with(',') {
                to = after + 1;
                to += gap(&text[to..line.end]);
            } else {
                let before = text[line.start..from].trim_end_matches([' ', '\t']);
                if before.ends_with(',') {
                    from = line.start + before.len() - 1;
                }
            }
            let left = format!("{}{}", &text[line.start..from], text[to..line.end].split('#').next().unwrap_or_default());
            Some(if left.trim().is_empty() { line } else { from..to })
        }
    }
}

/// How a file writes versions: the operator most of its requirements use, or none.
fn style(list: &[Declared]) -> Option<&'static str> {
    let count = |op: &str| list.iter().filter(|d| d.spec.contains(op)).count();
    let best = ["==", ">=", "~="].into_iter().max_by_key(|op| count(op))?;
    (count(best) * 2 > list.len()).then_some(best)
}

fn versioned(name: &str, version: Option<&str>, list: &[Declared]) -> String {
    match (style(list), version) {
        (Some(op), Some(v)) => format!("{name}{op}{v}"),
        _ => name.to_string(),
    }
}

/// Where and what to insert so that `name` is declared, with its version when the file writes
/// them. `None` when the file has no place for it (dependencies set by `setup.py`, or a list
/// that is not understood).
pub fn add(path: &Path, text: &str, name: &str, version: Option<&str>) -> Option<(usize, String)> {
    let list = declared(path, text);
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    if path.file_name().is_none_or(|n| n != "pyproject.toml") {
        return Some(add_line(text, &list, &versioned(name, version, &list), eol));
    }
    add_to_pyproject(text, &list, name, version, eol)
}

fn add_line(text: &str, list: &[Declared], entry: &str, eol: &str) -> (usize, String) {
    let key = |d: &Declared| normalize(&d.name);
    let sorted = list.len() > 2 && list.windows(2).all(|w| key(&w[0]) <= key(&w[1]));
    let next = sorted.then(|| list.iter().find(|d| key(d) > normalize(entry.split(['=', '>', '~']).next().unwrap_or(entry)))).flatten();
    if let Some(d) = next {
        return (line_around(text, d.range.start).start, format!("{entry}{eol}"));
    }
    // After the last line with text; a file that ended without a line ending still does.
    let end = text.trim_end().len();
    match (text.is_empty() || end == 0, text[end..].find('\n')) {
        (true, _) => (text.len(), format!("{entry}{eol}")),
        (false, Some(i)) => (end + i + 1, format!("{entry}{eol}")),
        (false, None) => (text.len(), format!("{eol}{entry}")),
    }
}

fn add_to_pyproject(text: &str, list: &[Declared], name: &str, version: Option<&str>, eol: &str) -> Option<(usize, String)> {
    let mut section = "";
    let mut at = 0;
    // Ends of the last lines with text of `[project]` and of Poetry's dependencies.
    let (mut project, mut poetry) = (None, None);
    let mut open: Option<usize> = None;
    for raw in text.split_inclusive('\n') {
        let start = at;
        at += raw.len();
        let (strings, line) = toml_strings(raw.trim_end_matches(['\n', '\r']));
        let body = line.trim();
        let after = strings.last().map_or(0, |(r, _)| r.end + 1);
        if let Some(from) = open {
            if let Some(i) = line[after..].find(']') {
                return Some(add_to_list(text, list, from, start + after + i, name, version, eol));
            }
            continue;
        }
        if let Some(s) = header(body) {
            section = s;
        }
        let (key, value) = body.split_once('=').map_or(("", ""), |(k, v)| (k.trim(), v.trim()));
        match section {
            "project" => {
                if key == "dynamic" && strings.iter().any(|(r, _)| &line[r.clone()] == "dependencies") {
                    return None;
                }
                if key == "dependencies" {
                    let bracket = line.find('=')? + 1 + line[line.find('=')? + 1..].find('[')?;
                    let from = after.max(bracket + 1);
                    match line[from..].find(']') {
                        Some(i) => return Some(add_to_list(text, list, start + bracket + 1, start + from + i, name, version, eol)),
                        None => open = Some(start + bracket + 1),
                    }
                }
                if !body.is_empty() {
                    project = Some(at);
                }
            }
            "tool.poetry.dependencies" if !body.is_empty() => {
                poetry = Some(at);
                if value.starts_with(['{', '[']) && body.matches(['{', '[']).count() != body.matches(['}', ']']).count() {
                    return None;
                }
            }
            _ => {}
        }
    }
    if open.is_some() {
        return None;
    }
    let (at, entry) = match (poetry, project) {
        (Some(at), _) => {
            // Poetry's own style: `^` with the version, unless the table does otherwise.
            let pinned = list.iter().filter(|d| d.form == Form::Key && d.spec.contains("\"==")).count() * 2 > list.len();
            (at, format!("{name} = \"{}\"", version.map_or("*".to_string(), |v| format!("{}{v}", if pinned { "==" } else { "^" }))))
        }
        (None, Some(at)) => (at, format!("dependencies = [\"{}\"]", versioned(name, version, list))),
        (None, None) => return None,
    };
    let lead = if text[..at].ends_with('\n') { "" } else { eol };
    Some((at, format!("{lead}{entry}{eol}")))
}

/// Adds to the list whose brackets enclose `from..to`.
fn add_to_list(text: &str, list: &[Declared], from: usize, to: usize, name: &str, version: Option<&str>, eol: &str) -> (usize, String) {
    let inside: Vec<Declared> = list.iter().filter(|d| d.form == Form::Item && d.range.start >= from && d.range.end <= to).cloned().collect();
    let entry = versioned(name, version, &inside);
    let Some(last) = inside.last() else {
        // Before a comment-only body's end, or straight into `[]`.
        return if text[from..to].contains('\n') { (line_around(text, to).start, format!("    \"{entry}\",{eol}")) } else { (from, format!("\"{entry}\"")) };
    };
    let quote = &text[last.range.end..last.range.end + 1];
    let entry = format!("{quote}{entry}{quote}");
    let end = last.range.end + 1;
    let line = line_around(text, last.range.start);
    // `"a",  # comment` or `"a"  # comment`: the new entry goes on the next line.
    let comma = text[end..].trim_start().starts_with(',');
    let own_line = text[line.start..last.range.start - 1].trim().is_empty() && line.end <= to;
    if own_line {
        let indent = &text[line.start..last.range.start - 1];
        if comma {
            return (line.end, format!("{indent}{entry},{eol}"));
        }
        // The comma has to come before a comment, and one edit cannot do both places: the
        // new entry goes above the last one instead.
        return (line.start, format!("{indent}{entry},{eol}"));
    }
    (end, format!(", {entry}"))
}

/// The files of the project that declare packages: `pyproject.toml`, the requirements files
/// in the root and those in `requirements/`. Constraints declare nothing.
pub fn files(root: &Path) -> Vec<PathBuf> {
    let list = |dir: &Path| -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        v.sort();
        v
    };
    let constraints = |p: &PathBuf| p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with("constraints"));
    let mut out: Vec<PathBuf> = list(root).into_iter().filter(|p| installed::is_requirements_file(p) && !constraints(p)).collect();
    out.extend(list(&root.join("requirements")).into_iter().filter(|p| p.extension().is_some_and(|e| e == "txt") && !constraints(p)));
    let pyproject = root.join("pyproject.toml");
    if pyproject.is_file() {
        out.insert(0, pyproject);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PYPROJECT: &str = "[build-system]\nrequires = [\"hatchling\"]\n\n[project]\nname = \"x\"\ndependencies = [\n    # web\n    \"Flask>=3\",  # app\n    \"requests[socks]>=2 ; python_version > '3'\"\n]\n\n[project.optional-dependencies]\ndev = [\"pytest\", 'ruff>=0.4']\n\n[tool.black]\ndependencies = [\"no\"]\n";

    fn names(path: &str, text: &str) -> Vec<String> {
        declared(Path::new(path), text).into_iter().map(|d| d.name).collect()
    }

    fn without(path: &str, text: &str, name: &str) -> String {
        let d = declared(Path::new(path), text).into_iter().find(|d| d.name == name).unwrap();
        let mut t = text.to_string();
        t.replace_range(remove(text, &d).unwrap(), "");
        t
    }

    fn with(path: &str, text: &str, name: &str, version: Option<&str>) -> String {
        let (at, what) = add(Path::new(path), text, name, version).unwrap();
        format!("{}{what}{}", &text[..at], &text[at..])
    }

    #[test]
    fn finds_what_is_declared() {
        assert_eq!(names("pyproject.toml", PYPROJECT), ["Flask", "requests", "pytest", "ruff"]);
        let poetry = "[tool.poetry.dependencies]\npython = \"^3.11\"\ndjango = \"^5\"\nuvicorn = { extras = [\"standard\"], version = \"*\" }\n[tool.poetry.group.dev.dependencies]\nblack = \"*\"\n[tool.poetry.scripts]\nx = \"y\"\n";
        assert_eq!(names("pyproject.toml", poetry), ["django", "uvicorn", "black"]);
        assert_eq!(names("requirements.txt", "a\r\n# c\r\n-r b.txt\r\nB>=1 # x\r\n"), ["a", "B"]);
        for broken in ["", "[project", "dependencies = [", "[project]\ndependencies = [\"a\"", "[project]\ndependencies = \"a\"\n"] {
            names("pyproject.toml", broken);
        }
        assert_eq!(names("pyproject.toml", "[project]\ndependencies = [\"a\""), ["a"]);
    }

    #[test]
    fn takes_out_only_its_own_text() {
        let r = "# web\r\nflask==3.0  # app\r\n\r\nrequests\r\nhashed==1 \\\r\n    --hash=sha256:1 \\\r\n    --hash=sha256:2\r\nlast";
        assert_eq!(without("requirements.txt", r, "flask"), r.replace("flask==3.0  # app\r\n", ""));
        assert!(without("requirements.txt", r, "hashed").ends_with("requests\r\nlast"));
        assert!(without("requirements.txt", r, "last").ends_with("sha256:2\r\n"));

        assert_eq!(without("pyproject.toml", PYPROJECT, "Flask"), PYPROJECT.replace("    \"Flask>=3\",  # app\n", ""));
        assert_eq!(without("pyproject.toml", PYPROJECT, "requests"), PYPROJECT.replace("    \"requests[socks]>=2 ; python_version > '3'\"\n", ""));
        assert!(without("pyproject.toml", PYPROJECT, "pytest").contains("dev = ['ruff>=0.4']"));
        assert!(without("pyproject.toml", PYPROJECT, "ruff").contains("dev = [\"pytest\"]"));
        assert_eq!(without("pyproject.toml", "[project]\ndependencies = [\"a\"]\n", "a"), "[project]\ndependencies = []\n");

        let poetry = "[tool.poetry.dependencies]\ndjango = \"^5\"  # x\nb = { version = \"1\" }\nc = { version = \"1\", extras = [\n  \"x\"] }\n";
        assert_eq!(without("pyproject.toml", poetry, "django"), poetry.replace("django = \"^5\"  # x\n", ""));
        let c = declared(Path::new("pyproject.toml"), poetry).into_iter().find(|d| d.name == "c").unwrap();
        assert_eq!(remove(poetry, &c), None);
    }

    #[test]
    fn adds_in_the_style_of_the_file() {
        assert_eq!(with("requirements.txt", "", "rich", Some("13.7")), "rich\n");
        assert_eq!(with("requirements.txt", "a==1\r\nb==2\r\n\r\n", "rich", Some("13.7")), "a==1\r\nb==2\r\nrich==13.7\r\n\r\n");
        assert_eq!(with("requirements.txt", "a\nb", "rich", Some("13.7")), "a\nb\nrich");
        assert_eq!(with("requirements.txt", "a>=1\nb>=1\nz>=1\n", "Rich", Some("13.7")), "a>=1\nb>=1\nRich>=13.7\nz>=1\n");
        assert_eq!(with("requirements.txt", "# -*- тест\nz~=1\n", "rich", None), "# -*- тест\nz~=1\nrich\n");

        let p = |text: &str| with("pyproject.toml", text, "rich", Some("13.7"));
        assert_eq!(p("[project]\nname = \"x\"\ndependencies = []\n"), "[project]\nname = \"x\"\ndependencies = [\"rich\"]\n");
        assert_eq!(p("[project]\ndependencies = [\"a>=1\", 'b>=2']\n"), "[project]\ndependencies = [\"a>=1\", 'b>=2', 'rich>=13.7']\n");
        assert_eq!(p("[project]\ndependencies = [\n  \"a\",  # x\n]\n"), "[project]\ndependencies = [\n  \"a\",  # x\n  \"rich\",\n]\n");
        assert_eq!(p("[project]\ndependencies = [\n  \"a\"  # x\n]\n"), "[project]\ndependencies = [\n  \"rich\",\n  \"a\"  # x\n]\n");
        assert_eq!(p("[project]\ndependencies = [\n    # none\n]\n"), "[project]\ndependencies = [\n    # none\n    \"rich\",\n]\n");
        assert_eq!(p("[project]\nname = \"x\"\n\n[tool.x]\n"), "[project]\nname = \"x\"\ndependencies = [\"rich\"]\n\n[tool.x]\n");
        assert_eq!(p("[project]\r\nname = \"x\""), "[project]\r\nname = \"x\"\r\ndependencies = [\"rich\"]\r\n");
        assert_eq!(p("[tool.poetry.dependencies]\npython = \"^3.11\"\n\n[x]\n"), "[tool.poetry.dependencies]\npython = \"^3.11\"\nrich = \"^13.7\"\n\n[x]\n");
        for none in ["", "[tool.ruff]\n", "[project]\ndynamic = [\"dependencies\"]\n", "[project]\ndependencies = [\n"] {
            assert_eq!(add(Path::new("pyproject.toml"), none, "rich", None), None, "{none:?}");
        }
    }

    #[test]
    fn what_is_written_is_read_again() {
        for text in [PYPROJECT, "[project]\ndependencies = []\n", "[project]\nname = 'x'\n", "[tool.poetry.dependencies]\n"] {
            let new = with("pyproject.toml", text, "rich", Some("13.7"));
            assert!(names("pyproject.toml", &new).contains(&"rich".to_string()), "{new}");
            assert_eq!(names("pyproject.toml", &without("pyproject.toml", &new, "rich")), names("pyproject.toml", text));
        }
    }
}
