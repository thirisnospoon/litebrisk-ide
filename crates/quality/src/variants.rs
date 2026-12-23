//! What to compare: two selections, or two functions, with what they need from their file.

use crate::facts::{Facts, Kind, MODULE};
use crate::speed::Job;
use std::collections::HashSet;

fn words(code: &str) -> impl Iterator<Item = &str> {
    code.split(|c: char| c != '_' && !c.is_alphanumeric()).filter(|w| !w.is_empty())
}

/// The statements of the module `text` that `code` needs: imports, functions, classes and
/// variables it names, and what those name in turn, in the order of the file.
fn needed(text: &str, code: &[&str]) -> String {
    let Some(tree) = syntax::parse_full(syntax::Lang::Python, text, None) else { return String::new() };
    let facts = Facts::of(&tree, text);
    let root = tree.root_node();
    let mut cursor = root.walk();
    // Every statement at the top with the names it gives.
    let statements: Vec<(&str, Vec<&str>)> = root
        .named_children(&mut cursor)
        .filter(|n| !n.is_error() && n.kind() != "future_import_statement" && n.kind() != "if_statement")
        .map(|n| {
            let r = n.byte_range();
            let inside = |at: usize| r.contains(&at);
            let defs = facts.defs.iter().filter(|d| d.parent == MODULE && !matches!(d.kind, Kind::Statement | Kind::Main) && inside(d.range.start)).map(|d| d.name.as_str());
            let imports = facts.imports.iter().filter(|i| i.owner == MODULE && i.bound != "*" && inside(i.range.start)).map(|i| i.bound.as_str());
            (&text[r.clone()], defs.chain(imports).collect())
        })
        .collect();
    let mut wanted: HashSet<&str> = code.iter().flat_map(|c| words(c)).collect();
    let mut taken = vec![false; statements.len()];
    loop {
        let next = (0..statements.len()).find(|&i| !taken[i] && statements[i].1.iter().any(|n| wanted.contains(n)));
        let Some(i) = next else { break };
        taken[i] = true;
        wanted.extend(words(statements[i].0));
    }
    statements.iter().zip(taken).filter(|s| s.1).map(|s| s.0 .0).collect::<Vec<_>>().join("\n")
}

/// A piece of code that is one function: how to call it, with its parameters as they are named.
fn call(code: &str) -> Option<(String, String)> {
    let facts = Facts::read(code)?;
    let mut top = facts.defs.iter().filter(|d| d.parent == MODULE);
    let d = top.next().filter(|d| d.kind == Kind::Function && !facts.broken)?;
    if top.next().is_some() || !code[..d.range.start].trim().is_empty() || !code[d.range.end..].trim().is_empty() {
        return None;
    }
    let args: Vec<&str> = d.params.iter().filter(|p| p.default.is_none() && !p.star).map(|p| p.name.as_str()).collect();
    Some((d.name.clone(), format!("{}({})", d.name, args.join(", "))))
}

/// The functions of a selection that holds exactly two.
fn two_functions(code: &str) -> Option<[String; 2]> {
    let facts = Facts::read(code).filter(|f| !f.broken)?;
    let top: Vec<_> = facts.defs.iter().filter(|d| d.parent == MODULE).collect();
    let [a, b] = top[..] else { return None };
    let functions = [a, b].iter().all(|d| d.kind == Kind::Function);
    functions.then(|| [code[a.range.clone()].to_string(), code[b.range.clone()].to_string()])
}

/// The comparison for `parts`, the selections without their shared indentation: two pieces of
/// code, or one with two functions. `file`: the text they are from.
pub fn job(parts: &[String], file: &str) -> Option<Job> {
    let both = match parts {
        [one] => two_functions(one)?,
        [a, b] => [a.clone(), b.clone()],
        _ => return None,
    };
    if both.iter().any(|p| p.trim().is_empty()) {
        return None;
    }
    let calls = [call(&both[0]), call(&both[1])];
    if let [Some((a, call_a)), Some((b, call_b))] = calls {
        // Two versions of one function: only the names tell them apart.
        if a != b {
            // Their own text is in the file.
            let mut setup = needed(file, &[&call_a, &call_b]);
            for code in &both {
                if !setup.contains(code.trim()) {
                    setup = format!("{setup}\n{code}").trim_start().to_string();
                }
            }
            return Some(Job { setup, a: call_a, b: call_b });
        }
    }
    let [a, b] = both;
    Some(Job { setup: needed(file, &[&a, &b]), a, b })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "from __future__ import annotations\nimport os, re\nimport json\nfrom x import *\n\nSIZE = 10\nDATA = make(SIZE)\n\ndef make(n):\n    return re.sub('', '', str(n))\n\ndef fast(xs, k=1):\n    return sum(xs)\n\ndef slow(xs):\n    return json.dumps(xs)\n\nif __name__ == '__main__':\n    slow(DATA)\n";

    fn job_of(parts: &[&str]) -> Option<Job> {
        job(&parts.iter().map(|p| p.to_string()).collect::<Vec<_>>(), FILE)
    }

    #[test]
    fn selections_bring_what_they_name() {
        let j = job_of(&["sorted(DATA)", "DATA.sort()  # é"]).unwrap();
        assert_eq!(j.setup, "import os, re\nSIZE = 10\nDATA = make(SIZE)\ndef make(n):\n    return re.sub('', '', str(n))");
        assert_eq!((j.a.as_str(), j.b.as_str()), ("sorted(DATA)", "DATA.sort()  # é"));
        assert_eq!(job_of(&["1 + 1", "2"]).unwrap().setup, "");
    }

    #[test]
    fn functions_are_called() {
        let both = "def fast(xs, k=1):\n    return sum(xs)\n\ndef slow(xs):\n    return json.dumps(xs)\n";
        let j = job_of(&[both]).unwrap();
        assert_eq!((j.a.as_str(), j.b.as_str()), ("fast(xs)", "slow(xs)"));
        assert!(j.setup.starts_with("import json\n") && j.setup.matches("def ").count() == 2, "{}", j.setup);
        let j = job(&["def f():\n    return 1".into(), "def g():\n    return 2".into()], "").unwrap();
        assert_eq!((j.a.as_str(), j.setup.as_str()), ("f()", "def f():\n    return 1\ndef g():\n    return 2"));
    }

    #[test]
    fn nothing_to_compare() {
        assert_eq!(job_of(&["x = 1"]), None);
        assert_eq!(job_of(&["a", "b", "c"]), None);
        assert_eq!(job_of(&["a", "  "]), None);
        assert_eq!(job_of(&[]), None);
        assert_eq!(job_of(&["def f(:\n  x\ndef g(): pass"]), None);
    }
}
