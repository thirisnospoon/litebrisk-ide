//! Analyze Stack Trace: the files a trace from another machine or a container names
//! (`/app/src/shop/cart.py`), found in the project by the end of their paths.

use crate::find_links;
use std::collections::HashMap;

/// The paths `text` names as places in files (`File "…", line N`, `path.js:12:5`), each once.
pub fn paths(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for link in text.lines().flat_map(find_links) {
        if !out.contains(&link.path) {
            out.push(link.path);
        }
    }
    out
}

/// For each of `paths` the file of the project it must be: the one that shares the longest
/// end with it, if there is only one. `files` are relative to the project, with `/`.
///
/// Where several share it, the folders the other paths were found in decide: with `/app/shop`
/// known to be `src/shop`, `/app/models.py` is `src/models.py` and not `old/models.py`.
pub fn match_files(paths: &[String], files: &[String]) -> HashMap<String, String> {
    let mut by_name: HashMap<String, Vec<&String>> = HashMap::new();
    for f in files {
        by_name.entry(name(f).to_lowercase()).or_default().push(f);
    }
    let mut found = HashMap::new();
    // Folder there → folder here (with the final `/`, or empty).
    let mut roots: Vec<(String, String)> = Vec::new();
    let mut unsure: Vec<(&String, String, Vec<&String>)> = Vec::new();
    for path in paths {
        let there = path.replace('\\', "/");
        if is_library(&there) {
            continue;
        }
        let Some(candidates) = by_name.get(&name(&there).to_lowercase()) else { continue };
        let longest = candidates.iter().map(|f| shared(&there, f)).max().unwrap_or(0);
        let best: Vec<&String> = candidates.iter().copied().filter(|f| shared(&there, f) == longest).collect();
        // Every package has these: the name alone says nothing.
        if longest == 1 && there.contains('/') && matches!(name(&there), "__init__.py" | "__main__.py") && !best.iter().any(|f| !f.contains('/')) {
            continue;
        }
        match best.as_slice() {
            [one] => {
                roots.push((head(&there, longest), head(one, longest)));
                found.insert(path.clone(), one.to_string());
            }
            _ => unsure.push((path, there, best)),
        }
    }
    for (path, there, best) in unsure {
        let mut fits: Vec<&String> =
            best.into_iter().filter(|f| roots.iter().any(|(from, to)| there.strip_prefix(from.as_str()).is_some_and(|rest| format!("{to}{rest}") == **f))).collect();
        fits.dedup();
        if let [one] = fits.as_slice() {
            found.insert(path.clone(), one.to_string());
        }
    }
    found
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Installed packages and the standard library: a file of the project with the same name
/// (`config.py`) is another file.
pub(crate) fn is_library(path: &str) -> bool {
    let mut parts = path.split('/').peekable();
    while let Some(p) = parts.next() {
        let lower = p.to_ascii_lowercase();
        if matches!(lower.as_str(), "site-packages" | "dist-packages" | "node_modules") {
            return true;
        }
        // `lib/python3.12/json/decoder.py`, `Python312\Lib\json\decoder.py`.
        let python = |s: &str| s.starts_with("python") && s.ends_with(|c: char| c.is_ascii_digit());
        if parts.peek().is_some_and(|next| lower == "lib" && python(next) || python(&lower) && next.eq_ignore_ascii_case("lib")) {
            return true;
        }
    }
    false
}

/// How many names at the end of both paths are the same.
fn shared(a: &str, b: &str) -> usize {
    a.rsplit('/').zip(b.rsplit('/')).take_while(|(x, y)| x.eq_ignore_ascii_case(y)).count()
}

/// `path` without its last `n` names.
fn head(path: &str, n: usize) -> String {
    let mut end = path.len();
    for _ in 0..n {
        end = path[..end].trim_end_matches('/').rfind('/').map_or(0, |i| i + 1);
    }
    path[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matched(paths: &[&str], files: &[&str]) -> Vec<Option<String>> {
        let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
        let files: Vec<String> = files.iter().map(|p| p.to_string()).collect();
        let m = match_files(&paths, &files);
        paths.iter().map(|p| m.get(p).cloned()).collect()
    }

    fn one(path: &str, files: &[&str]) -> Option<String> {
        matched(&[path], files).remove(0)
    }

    #[test]
    fn the_longest_end_wins() {
        let files = ["main.py", "src/shop/cart.py", "old/shop/cart.py", "old/cart.py", "backend/manage.py"];
        assert_eq!(one("/app/src/shop/cart.py", &files).as_deref(), Some("src/shop/cart.py"));
        assert_eq!(one(r"D:\build\old\shop\cart.py", &files).as_deref(), Some("old/shop/cart.py"));
        assert_eq!(one("/app/main.py", &files).as_deref(), Some("main.py"));
        // A folder copied under another name: the only file of that name.
        assert_eq!(one("/srv/manage.py", &files).as_deref(), Some("backend/manage.py"));
        // Two are as good: none is chosen.
        assert_eq!(one("/app/shop/cart.py", &files), None);
        assert_eq!(one("/app/other.py", &files), None);
    }

    #[test]
    fn other_frames_decide_between_equals() {
        let files = ["src/shop/cart.py", "src/models.py", "old/models.py"];
        assert_eq!(matched(&["/app/models.py", "/app/shop/cart.py"], &files), [Some("src/models.py".into()), Some("src/shop/cart.py".into())]);
        assert_eq!(matched(&["/elsewhere/models.py", "/app/shop/cart.py"], &files)[0], None);
    }

    #[test]
    fn libraries_are_not_the_project() {
        let files = ["json/decoder.py", "config.py", "pkg/__init__.py", "python/lib.py"];
        assert_eq!(one("/usr/local/lib/python3.12/json/decoder.py", &files), None);
        assert_eq!(one(r"C:\Python312\Lib\logging\config.py", &files), None);
        assert_eq!(one("/app/.venv/lib/python3.12/site-packages/flask/config.py", &files), None);
        assert_eq!(one("/app/node_modules/x/config.py", &files), None);
        assert_eq!(one("/app/other/__init__.py", &files), None);
        assert_eq!(one("/app/pkg/__init__.py", &files).as_deref(), Some("pkg/__init__.py"));
        assert_eq!(one("/app/python/lib.py", &files).as_deref(), Some("python/lib.py"));
    }

    #[test]
    fn paths_of_a_trace() {
        let python = "Traceback (most recent call last):\n  File \"/app/a.py\", line 3, in <module>\n    f()\n  File \"/app/a.py\", line 1, in f\n  File \"<string>\", line 1, in g\nValueError: x\n";
        assert_eq!(paths(python), ["/app/a.py"]);
        let js = "TypeError: x is not a function\n    at run (/srv/web/src/app.js:10:5)\n    at C:\\web\\src\\b.ts:2:1\n    at node:internal/main:1:1\n";
        assert_eq!(paths(js), ["/srv/web/src/app.js", r"C:\web\src\b.ts"]);
        assert!(paths("nothing here").is_empty());
    }

    #[test]
    fn heads() {
        assert_eq!(head("/app/shop/cart.py", 1), "/app/shop/");
        assert_eq!(head("/app/shop/cart.py", 2), "/app/");
        assert_eq!(head("cart.py", 1), "");
    }
}
