//! Findings of the additional ruff rules that are wrong more often than right: names an
//! override has to keep, values that only look like types, code a test runs for its error.
//! ruff looks at one file and cannot tell; here such findings are left out. Not in projects
//! that chose the rule themselves.

use crate::Diagnostic;
use std::path::Path;

/// Tests look into what they test, and run code for the error it raises.
pub(crate) fn in_tests(root: &Path, file: &Path) -> bool {
    let rel = file.strip_prefix(root).unwrap_or(file);
    let name = rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    name.starts_with("test_") || name.ends_with("_test.py") || name == "conftest.py" || name == "tests.py" || rel.iter().any(|d| d == "tests" || d == "test")
}

/// Whether [`is_doubtful`] looks at the text for this code.
pub(crate) fn wants_text(code: &str) -> bool {
    matches!(code, "E721" | "N802" | "N803" | "N804" | "N805")
}

/// Whether `d` had better not be shown. `lines`: of its file, for the codes that need them.
pub(crate) fn is_doubtful(d: &Diagnostic, root: &Path, lines: &[String]) -> bool {
    let code = d.code.as_str();
    let naming = code.starts_with("N80") || matches!(code, "A001" | "A002" | "A004");
    if naming && d.file.extension().is_some_and(|e| e == "pyi") {
        // A stub repeats the names of the code it describes.
        return true;
    }
    match code {
        "SLF001" | "B015" | "B018" => in_tests(root, &d.file),
        // A package offers names of its own under the names of built-in ones.
        "A004" => d.file.file_name().is_some_and(|n| n == "__init__.py"),
        // `dtype == object` compares values that are no types.
        "E721" => !lines.get(d.start.line..=d.end.line).is_some_and(|l| l.iter().any(|l| l.contains("type("))),
        // Tests are named after what they test.
        "N802" | "N803" => in_tests(root, &d.file) || may_override(lines, d.start.line),
        "N804" | "N805" => {
            let name: String = lines.get(d.start.line).map(|l| l.chars().skip(d.start.col).take_while(|c| c.is_alphanumeric() || *c == '_').collect()).unwrap_or_default();
            // Decorators make class methods too, and `self` has other spellings.
            ["cls", "klass", "mcs", "mcls", "metacls", "slf", "_"].iter().any(|p| name.starts_with(p))
                // A decorator or a metaclass may call it without the object.
                || code == "N805" && (name.contains("self") || is_decorated(lines, d.start.line) || may_override(lines, d.start.line))
                // The object of a metaclass is a class.
                || code == "N804" && name == "self" && !is_decorated(lines, d.start.line)
        }
        _ => false,
    }
}

fn is_def(line: &str) -> bool {
    line.trim_start().starts_with("def ") || line.trim_start().starts_with("async def ")
}

/// The line of the `def` whose header the line `at` is in.
fn def_above(lines: &[String], at: usize) -> Option<usize> {
    lines.iter().take(at + 1).rposition(|l| is_def(l))
}

fn is_decorated(lines: &[String], at: usize) -> bool {
    // A decorator may end on a line of its own.
    def_above(lines, at).and_then(|d| d.checked_sub(1)).is_some_and(|above| lines[above].trim_start().starts_with(['@', ')']))
}

/// Whether the function with a line at `at` is a method of a class with a base, which may
/// have chosen the name.
fn may_override(lines: &[String], at: usize) -> bool {
    let indent = |l: &str| l.len() - l.trim_start().len();
    let Some(def) = def_above(lines, at) else { return false };
    let mut depth = indent(&lines[def]);
    for l in lines[..def].iter().rev() {
        let t = l.trim_start();
        // The end of a header that takes several lines says nothing.
        if t.is_empty() || t.starts_with(['#', ')']) || indent(l) >= depth {
            continue;
        }
        if let Some(class) = t.strip_prefix("class ") {
            let bases = class.split_once('(').map(|(_, b)| b.split(')').next().unwrap_or("").trim());
            return bases.is_some_and(|b| b != "object" && (!b.is_empty() || !class.contains(')')));
        }
        if is_def(l) {
            return false;
        }
        depth = indent(l);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Pos, Severity};

    fn doubtful(code: &str, file: &str, text: &str, at: &str) -> bool {
        let b = text.find(at).unwrap();
        let line = text[..b].matches('\n').count();
        let start = Pos { line, col: text[..b].rsplit('\n').next().unwrap().chars().count() };
        let d = Diagnostic { file: file.into(), code: code.into(), message: String::new(), severity: Severity::Weak, start, end: Pos { line, col: 99 }, fix: None, noqa_line: None };
        is_doubtful(&d, Path::new(""), &text.split('\n').map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn overrides() {
        let method = |head: &str| format!("{head}\n    x = 1\n\n    def a(self): ...\n\n    @deco\n    def visitName(\n        self, nodeName\n    ): ...\n");
        for head in ["class A(Base):", "class A(\n    Base,\n):", "class A(metaclass=M):", "class A(Base[int]):"] {
            assert!(doubtful("N802", "a.py", &method(head), "visitName") && doubtful("N803", "a.py", &method(head), "nodeName"), "{head}");
        }
        for head in ["class A:", "class A():", "class A(object):", "if x:"] {
            assert!(!doubtful("N802", "a.py", &method(head), "visitName"), "{head}");
        }
        assert!(!doubtful("N802", "a.py", "class A(B):\n    def f(self):\n        def Inner(): ...\n", "Inner"));
        assert!(!doubtful("N802", "a.py", "class A(B): ...\n\ndef Top(): ...\n", "Top"));
        assert!(!doubtful("N803", "a.py", "f = lambda X: X\n", "X"));
    }

    #[test]
    fn others() {
        assert!(doubtful("E721", "a.py", "if dtype == object: ...\n", "dtype") && !doubtful("E721", "a.py", "if type(a) == int: ...\n", "type"));
        assert!(doubtful("N805", "a.py", "    def f(cls, v): ...\n", "cls") && doubtful("N805", "a.py", "    def f(__self): ...\n", "__self"));
        assert!(!doubtful("N805", "a.py", "    def f(value): ...\n", "value") && !doubtful("N805", "a.py", "class A:\n    def f(x): ...\n", "x"));
        assert!(doubtful("N804", "a.py", "class A(type):\n    def f(self): ...\n", "self") && !doubtful("N804", "a.py", "class A:\n    @classmethod\n    def f(self): ...\n", "self"));
        assert!(doubtful("N805", "a.py", "class A:\n    @jump(1)\n    def f(output): ...\n", "output") && doubtful("N805", "a.py", "class A(B):\n    def f(text): ...\n", "text"));
        assert!(doubtful("N802", "test_a.py", "def test_Shop(): ...\n", "test_") && !doubtful("N802", "a.py", "def Shop(): ...\n", "Shop"));
        assert!(doubtful("A001", "a.pyi", "id: int\n", "id") && !doubtful("A001", "a.py", "id = 1\n", "id"));
        assert!(doubtful("A004", "pkg/__init__.py", "from .x import open\n", "open") && !doubtful("A004", "pkg/a.py", "from .x import open\n", "open"));
        assert!(doubtful("B018", "tests/a.py", "1 / 0\n", "1") && !doubtful("B018", "a.py", "f.close\n", "f"));
        // A place that is not in the text any more.
        assert!(!doubtful("N805", "a.py", "x\n", "x"));
    }

    #[test]
    fn folders_of_tests() {
        let root = Path::new("/work/tests/shop");
        let at = |rel: &str| in_tests(root, &root.join(rel));
        assert!(at("tests/a.py") && at("test_a.py") && at("pkg/conftest.py"));
        assert!(!at("shop/a.py") && !at("latest.py"));
    }
}
