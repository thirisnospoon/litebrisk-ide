//! Refactorings over a corpus of real Python files: no panics, and every result still parses.
//!
//! Ignored by default (it needs a corpus and takes a while). Run it on CPython's standard
//! library, for example:
//!
//! ```text
//! LITEBRISK_IDE_CORPUS=C:\Python314\Lib cargo test --release -p syntax --test corpus -- --ignored --nocapture
//! ```
//!
//! `LITEBRISK_IDE_CORPUS_LIMIT` caps the number of files. Each failure is printed with the file,
//! the refactoring and the byte offset; the test fails if there is any.

use std::ops::Range;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use syntax::signature::{definition_at, rename_in_body};
use syntax::{extract_method, inline_at, parse_full, Inline, Lang, MethodPlan, Tree};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            // Deliberately broken files live in test data folders; CPython's test_grammar.py
            // uses syntax tree-sitter's grammar does not know (`return 1, *x`).
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !matches!(name, "__pycache__" | "badsyntax" | "tokenizedata") {
                files(&p, out);
            }
        } else if p.extension().is_some_and(|e| e == "py")
            && !p.ends_with("test/test_grammar.py")
            && !p.file_name().is_some_and(|n| n == "test_test_grammar.py")
        {
            out.push(p);
        }
    }
}

fn parse(text: &str) -> Option<Tree> {
    parse_full(Lang::Python, text, None)
}

fn parses(text: &str) -> bool {
    parse(text).is_some_and(|t| !t.root_node().has_error())
}

/// The first line with a syntax error in a result that does not parse, for the report.
fn first_error(text: &str) -> String {
    let Some(tree) = parse(text) else { return String::new() };
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if n.is_error() || n.is_missing() {
            let row = n.start_position().row;
            return format!(" (line {}: {})", row + 1, text.lines().nth(row).unwrap_or("").trim());
        }
        if n.has_error() {
            let mut c = n.walk();
            let children: Vec<_> = n.children(&mut c).collect();
            stack.extend(children.into_iter().rev());
        }
    }
    String::new()
}

/// Applies byte edits given on the same text; overlapping edits are a bug of the refactoring.
fn apply(text: &str, mut edits: Vec<(Range<usize>, String)>) -> Result<String, String> {
    edits.sort_by_key(|e| (e.0.start, e.0.end));
    for w in edits.windows(2) {
        if w[0].0.end > w[1].0.start {
            return Err(format!("overlapping edits {:?} and {:?}", w[0].0, w[1].0));
        }
    }
    let mut out = text.to_string();
    for (r, s) in edits.into_iter().rev() {
        if r.end > out.len() || !out.is_char_boundary(r.start) || !out.is_char_boundary(r.end) {
            return Err(format!("edit {r:?} outside the text or inside a character"));
        }
        out.replace_range(r, &s);
    }
    Ok(out)
}

fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect()
}

/// The editor's way of applying an Extract Method plan (`editor/extract.rs`).
fn apply_plan(text: &str, plan: &MethodPlan) -> Result<String, String> {
    let starts = line_starts(text);
    let line_start = |l: usize| starts[l];
    let line_end = |l: usize| starts.get(l + 1).map_or(text.len(), |s| s - 1);
    let call = match &plan.expr {
        Some(e) => (e.clone(), plan.call.clone()),
        None => (line_start(plan.rows.start)..line_end(plan.rows.end - 1), plan.call.clone()),
    };
    let def = plan.def.join("\n");
    let blank = "\n".repeat(plan.blank);
    let insert = if plan.def_row <= plan.rows.start {
        let at = line_start(plan.def_row);
        (at..at, format!("{def}\n{blank}"))
    } else if plan.def_row < starts.len() {
        let at = line_start(plan.def_row);
        (at..at, format!("{blank}{def}\n"))
    } else {
        (text.len()..text.len(), format!("\n{blank}{def}"))
    };
    apply(text, [vec![call, insert], plan.repeats.clone()].concat())
}

#[derive(Default)]
struct Report {
    tried: usize,
    applied: usize,
    failures: Vec<String>,
    slowest: (Duration, String),
}

impl Report {
    fn run<T>(&mut self, what: &str, path: &Path, at: usize, f: impl FnOnce() -> T) -> Option<T> {
        self.tried += 1;
        let t = Instant::now();
        let r = catch_unwind(AssertUnwindSafe(f));
        let took = t.elapsed();
        if took > self.slowest.0 {
            self.slowest = (took, format!("{what} at {}:{at}", path.display()));
        }
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                let msg = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                self.failures.push(format!("PANIC {what} at {}:{at}: {msg}", path.display()));
                None
            }
        }
    }

    fn check(&mut self, what: &str, path: &Path, at: usize, text: &str, result: Result<String, String>) {
        self.applied += 1;
        match result {
            Ok(out) if parses(&out) => {}
            Ok(out) => {
                self.failures.push(format!("BROKEN {what} at {}:{at}: the result does not parse{}{}", path.display(), first_error(&out), changed(text, &out)))
            }
            Err(e) => self.failures.push(format!("BAD EDITS {what} at {}:{at}: {e}", path.display())),
        }
    }
}

/// With LITEBRISK_IDE_CORPUS_SHOW set: the changed lines, before and after.
fn changed(before: &str, after: &str) -> String {
    if std::env::var_os("LITEBRISK_IDE_CORPUS_SHOW").is_none() {
        return String::new();
    }
    let (b, a): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    let head = b.iter().zip(&a).take_while(|(x, y)| x == y).count();
    let tail = b.iter().rev().zip(a.iter().rev()).take_while(|(x, y)| x == y).count().min(b.len().min(a.len()) - head);
    format!("\n--- before\n{}\n+++ after\n{}\n", b[head..b.len() - tail].join("\n"), a[head..a.len() - tail].join("\n"))
}

/// The nodes of the kinds wanted, in document order.
fn nodes<'t>(tree: &'t Tree, kinds: &[&str]) -> Vec<tree_sitter::Node<'t>> {
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if kinds.contains(&n.kind()) {
            out.push(n);
        }
        let mut c = n.walk();
        let children: Vec<_> = n.children(&mut c).collect();
        stack.extend(children.into_iter().rev());
    }
    out
}

fn corpus_file(path: &Path, text: &str, report: &mut Report) {
    let Some(tree) = parse(text) else { return };
    if tree.root_node().has_error() {
        return;
    }
    // Extract Method: each statement of a function body on its own, then each body's statements
    // from one to the end (which may return), and each call expression.
    for body in nodes(&tree, &["block"]).into_iter().filter(|b| b.parent().is_some_and(|p| p.kind() == "function_definition")) {
        let mut c = body.walk();
        let stmts: Vec<_> = body.named_children(&mut c).filter(|n| n.kind() != "comment").collect();
        for (i, s) in stmts.iter().enumerate() {
            let sel = s.start_byte()..s.end_byte();
            if let Some(Ok(plan)) = report.run("extract statement", path, sel.start, || extract_method(&tree, text, sel.clone(), "zz_extracted")) {
                let r = apply_plan(text, &plan);
                report.check("extract statement", path, sel.start, text, r);
            }
            if i > 0 && i + 1 < stmts.len() {
                let tail = s.start_byte()..stmts[stmts.len() - 1].end_byte();
                if let Some(Ok(plan)) = report.run("extract tail", path, tail.start, || extract_method(&tree, text, tail.clone(), "zz_extracted")) {
                    let r = apply_plan(text, &plan);
                    report.check("extract tail", path, tail.start, text, r);
                }
            }
        }
    }
    for call in nodes(&tree, &["call", "binary_operator"]).into_iter().step_by(7) {
        let sel = call.byte_range();
        if let Some(Ok(plan)) = report.run("extract expression", path, sel.start, || extract_method(&tree, text, sel.clone(), "zz_extracted")) {
            let r = apply_plan(text, &plan);
            report.check("extract expression", path, sel.start, text, r);
        }
    }
    // Inline: every function name in a `def`, and every assigned variable.
    let mut targets: Vec<usize> = Vec::new();
    for f in nodes(&tree, &["function_definition"]) {
        if let Some(n) = f.child_by_field_name("name") {
            targets.push(n.start_byte());
        }
    }
    for a in nodes(&tree, &["assignment"]) {
        if let Some(l) = a.child_by_field_name("left").filter(|l| l.kind() == "identifier") {
            targets.push(l.start_byte());
        }
    }
    for at in targets {
        let Some(Ok(inline)) = report.run("inline", path, at, || inline_at(&tree, text, at)) else { continue };
        match inline {
            Inline::Variable { edits, .. } => report.check("inline variable", path, at, text, apply(text, edits)),
            Inline::Function { all, this, .. } => {
                if let Some(edits) = all {
                    report.check("inline function (all)", path, at, text, apply(text, edits));
                }
                if let Some(edits) = this {
                    report.check("inline function (this)", path, at, text, apply(text, edits));
                }
            }
        }
    }
    // Change Signature's body rename: the first parameter that is not self/cls.
    for f in nodes(&tree, &["function_definition"]) {
        let Some(name) = f.child_by_field_name("name") else { continue };
        let at = name.start_byte();
        let Some(Some(def)) = report.run("definition", path, at, || definition_at(&tree, text, at)) else { continue };
        let Some(p) = def.params.iter().find(|p| p.name != "self" && p.name != "cls" && !p.name.is_empty() && p.text.starts_with(&p.name)) else { continue };
        let renames = vec![(p.name.clone(), "zz_renamed".to_string())];
        let Some(Ok(mut edits)) = report.run("rename parameter", path, at, || rename_in_body(&tree, text, at, &renames)) else { continue };
        edits.push((p.range.start..p.range.start + p.name.len(), "zz_renamed".to_string()));
        report.check("rename parameter", path, at, text, apply(text, edits));
    }
}

#[test]
#[ignore]
fn refactorings_over_a_corpus() {
    let Some(dir) = std::env::var_os("LITEBRISK_IDE_CORPUS") else {
        eprintln!("set LITEBRISK_IDE_CORPUS to a folder of Python files");
        return;
    };
    let limit: usize = std::env::var("LITEBRISK_IDE_CORPUS_LIMIT").ok().and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
    let mut list = Vec::new();
    files(Path::new(&dir), &mut list);
    list.truncate(limit);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let started = Instant::now();
    // Files are handed out one at a time, so one huge file does not hold up a whole share.
    // Slow files and failures are printed as they come, not only at the end.
    let reports: Vec<Report> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut report = Report::default();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(path) = list.get(i) else { break };
                        let Ok(text) = std::fs::read_to_string(path) else { continue };
                        // Keep CRLF files: the editor sees them with \n, so normalize the same way.
                        let text = text.replace("\r\n", "\n");
                        let (t, failed) = (Instant::now(), report.failures.len());
                        corpus_file(path, &text, &mut report);
                        for f in &report.failures[failed..] {
                            eprintln!("{f}");
                        }
                        if t.elapsed() > Duration::from_secs(10) {
                            eprintln!("slow file: {} took {:.0} s", path.display(), t.elapsed().as_secs_f64());
                        }
                        if (i + 1).is_multiple_of(200) {
                            eprintln!("{} of {} files, {:.0} s", i + 1, list.len(), started.elapsed().as_secs_f64());
                        }
                    }
                    report
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).collect()
    });
    let mut report = Report::default();
    for r in reports {
        report.tried += r.tried;
        report.applied += r.applied;
        report.failures.extend(r.failures);
        if r.slowest.0 > report.slowest.0 {
            report.slowest = r.slowest;
        }
    }
    eprintln!(
        "{} files, {} refactorings tried, {} applied, {} failures in {:.1} s on {threads} threads; slowest {:.0} ms ({})",
        list.len(),
        report.tried,
        report.applied,
        report.failures.len(),
        started.elapsed().as_secs_f64(),
        report.slowest.0.as_secs_f64() * 1000.0,
        report.slowest.1
    );
    assert!(report.failures.is_empty(), "{} failures", report.failures.len());
}
