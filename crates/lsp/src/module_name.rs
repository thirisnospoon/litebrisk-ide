//! What a file of the project is called in an import.

use std::path::Path;

/// Dotted module name of `path` (a `.py` / `.pyi` file or a package folder) inside the
/// project `root`, as ty resolves first-party code: from the root, or from `src/`.
pub fn module_name(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let mut parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if parts.len() > 1 && parts[0] == "src" {
        parts.remove(0);
    }
    let last = parts.pop()?;
    let stem = last.strip_suffix(".pyi").or_else(|| last.strip_suffix(".py")).unwrap_or(&last).to_string();
    if stem != "__init__" {
        parts.push(stem);
    }
    let ok = !parts.is_empty() && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c == '_' || c.is_alphanumeric()));
    ok.then(|| parts.join("."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn module_names() {
        let root = PathBuf::from("/p");
        assert_eq!(module_name(&root, &root.join("pkg")).as_deref(), Some("pkg"));
        assert_eq!(module_name(&root, &root.join("pkg").join("util.py")).as_deref(), Some("pkg.util"));
        assert_eq!(module_name(&root, &root.join("src").join("app").join("__init__.py")).as_deref(), Some("app"));
        assert_eq!(module_name(&root, &root.join("my-scripts")), None);
    }
}
