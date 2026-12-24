//! Search by structure through the project's Python files, and the replacement in one file.
//! The files are read on several threads; only those that have the pattern's words are parsed.

use project::FileList;
use search::{Match, Results};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use syntax::pattern::{Pattern, Replacement, Rewrite};
use syntax::Lang;

#[derive(Clone, Debug, Default)]
pub struct Found {
    pub results: Results,
    /// The text of each file with matches as it was searched, by its index: [`text_mark`].
    pub marks: HashMap<usize, u64>,
}

impl Found {
    /// Which match of its file match `i` is, counted from 0.
    pub fn ordinal(&self, i: usize) -> usize {
        let m = &self.results.matches;
        m[..i].iter().rev().take_while(|x| x.file == m[i].file).count()
    }
}

/// Tells whether a text is the one searched. An open file may have other line ends than on the
/// disk, and no byte order mark.
pub fn text_mark(text: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in text.trim_start_matches('\u{feff}').bytes().filter(|b| *b != b'\r') {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

pub fn is_python(rel: &str) -> bool {
    [".py", ".pyi", ".pyw"].iter().any(|e| rel.ends_with(e))
}

/// The matches in the Python files of `list` that `wanted` lets through, in the order of the
/// files; `limit` of them at most. `texts`: what open editors hold, by path in the project.
/// `done` counts the files looked at.
pub fn find(
    list: &FileList,
    texts: &HashMap<String, String>,
    pattern: &Pattern,
    wanted: impl Fn(&str) -> bool + Sync,
    limit: usize,
    cancel: &AtomicBool,
    done: &AtomicUsize,
) -> Found {
    let files: Vec<usize> = (0..list.files.len()).filter(|&i| is_python(&list.files[i]) && wanted(&list.files[i])).collect();
    let (next, count) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let out: Mutex<Vec<(usize, u64, Vec<Match>)>> = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 8).min(files.len().max(1));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut mine = Vec::new();
                while !cancel.load(Ordering::Relaxed) && count.load(Ordering::Relaxed) < limit {
                    let Some(&i) = files.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                    let rel = &list.files[i];
                    let read;
                    let text = match texts.get(rel) {
                        Some(t) => Some(t),
                        None => {
                            read = search::read_text(&list.root.join(rel));
                            read.as_ref()
                        }
                    };
                    let found = text.map(|t| (text_mark(t), matches_in(i, t, pattern, limit))).filter(|(_, m)| !m.is_empty());
                    if let Some((mark, m)) = found {
                        count.fetch_add(m.len(), Ordering::Relaxed);
                        mine.push((i, mark, m));
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                }
                out.lock().unwrap_or_else(|e| e.into_inner()).extend(mine);
            });
        }
    });
    let mut all = out.into_inner().unwrap_or_else(|e| e.into_inner());
    all.sort_by_key(|f| f.0);
    let marks = all.iter().map(|(i, mark, _)| (*i, *mark)).collect();
    let mut matches: Vec<Match> = all.into_iter().flat_map(|f| f.2).collect();
    let truncated = matches.len() >= limit;
    matches.truncate(limit);
    let mut with: Vec<usize> = matches.iter().map(|m| m.file).collect();
    with.dedup();
    Found { results: Results { files_with_matches: with.len(), files_searched: done.load(Ordering::Relaxed), matches, truncated }, marks }
}

fn matches_in(file: usize, text: &str, pattern: &Pattern, limit: usize) -> Vec<Match> {
    if !pattern.may_match(text.as_bytes()) {
        return Vec::new();
    }
    let Some(tree) = syntax::parse_full(Lang::Python, text, None) else { return Vec::new() };
    let (mut line, mut counted) = (0, 0);
    let at = |r: Range<usize>| {
        line += memchr::memchr_iter(b'\n', &text.as_bytes()[counted..r.start]).count();
        counted = r.start;
        Match::at(file, line, text, r)
    };
    pattern.find(&tree, text, limit).into_iter().map(at).collect()
}

/// Replaces matches of one file: all of them, or those whose numbers are in `chosen`. None when
/// the text is not the one that was searched (`mark`).
pub fn replace(text: &str, mark: u64, pattern: &Pattern, with: &Replacement, chosen: Option<&HashSet<usize>>) -> Option<Rewrite> {
    if text_mark(text) != mark {
        return None;
    }
    let tree = syntax::parse_full(Lang::Python, text, None)?;
    let ranges: Option<HashSet<Range<usize>>> = chosen.map(|c| pattern.find(&tree, text, usize::MAX).into_iter().enumerate().filter(|(i, _)| c.contains(i)).map(|f| f.1).collect());
    Some(pattern.rewrite(&tree, text, with, |r| ranges.as_ref().is_none_or(|s| s.contains(r))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str, files: &[(&str, &str)]) -> FileList {
        let dir = std::env::temp_dir().join(format!("litebrisk-структура {name}-{}", std::process::id()));
        for (f, text) in files {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        FileList { files: files.iter().map(|f| f.0.to_string()).collect(), root: dir }
    }

    fn search_all(list: &FileList, texts: &HashMap<String, String>, pattern: &str, limit: usize) -> Found {
        find(list, texts, &Pattern::new(pattern, "").unwrap(), |_| true, limit, &AtomicBool::new(false), &AtomicUsize::new(0))
    }

    #[test]
    fn a_project_is_searched() {
        let list = project("find", &[("a.py", "x = 1\r\nf(1)\r\n  \r\nf(ї, f(2))\r\n"), ("b/ґ.py", "f(3)\n"), ("c.txt", "f(4)"), ("d.py", "g(1)\n"), ("e.py", "f(5)\n")]);
        let texts = HashMap::from([("e.py".to_string(), "\n\nf(6)\n".to_string())]);
        let found = search_all(&list, &texts, "f($x*$)", 100);
        let shown: Vec<_> = found.results.matches.iter().map(|m| (m.file, m.line, m.col.clone(), m.text.as_str())).collect();
        assert_eq!(shown, [(0, 1, 0..4, "f(1)"), (0, 3, 0..10, "f(ї, f(2))"), (0, 3, 5..9, "f(ї, f(2))"), (1, 0, 0..4, "f(3)"), (4, 2, 0..4, "f(6)")]);
        assert_eq!((found.results.files_with_matches, found.results.files_searched, found.results.truncated), (3, 4, false));
        assert_eq!((found.ordinal(0), found.ordinal(2), found.ordinal(3)), (0, 2, 0));
        assert!(search_all(&list, &texts, "f($x*$)", 2).results.truncated);
        let stopped = find(&list, &texts, &Pattern::new("f($x*$)", "").unwrap(), |_| true, 9, &AtomicBool::new(true), &AtomicUsize::new(0));
        assert!(stopped.results.matches.is_empty());
        let some = find(&list, &texts, &Pattern::new("f($x*$)", "").unwrap(), |f| f.starts_with("b/"), 9, &AtomicBool::new(false), &AtomicUsize::new(0));
        assert_eq!(some.results.matches.len(), 1);
        std::fs::remove_dir_all(&list.root).unwrap();
    }

    #[test]
    fn only_the_text_that_was_searched_is_changed() {
        let p = Pattern::new("f($x$)", "").unwrap();
        let g = Replacement::new("g($x$)", &p).unwrap();
        let t = "f(1)\nf(2)\n";
        let mark = text_mark(t);
        assert_eq!(replace(t, mark, &p, &g, None).unwrap().apply(t), "g(1)\ng(2)\n");
        assert_eq!(replace(t, mark, &p, &g, Some(&HashSet::from([1]))).unwrap().apply(t), "f(1)\ng(2)\n");
        // The same file opened: other line ends.
        assert_eq!(replace("f(1)\r\nf(2)\r\n", mark, &p, &g, None).unwrap().done, 2);
        assert_eq!(replace("f(1)\nf(3)\n", mark, &p, &g, None), None);
    }

    /// `cargo test --release -p index structural_bench -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn structural_bench() {
        let body: String = (0..60).map(|i| format!("def f{i}(a, b=None):\n    \"\"\"Text of {i}.\"\"\"\n    if a == {i}:\n        return [x for x in b if x]\n    return open(a, 'r').read()\n\n\n")).collect();
        let names: Vec<String> = (0..10_000).map(|i| format!("p{}/m{i}.py", i % 100)).collect();
        let files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), body.as_str())).collect();
        let list = project("bench", &files);
        // The first has a word no file has; the words of the others are in every file, so each
        // of the 4 million lines is parsed.
        for pattern in ["requests.get($u$)", "$x$ == None", "open($p$, $m$)", "def $f$($a*$, $b$=[], $c*$):\n    $d+$"] {
            let started = std::time::Instant::now();
            let found = search_all(&list, &HashMap::new(), pattern, 10_000);
            eprintln!("{pattern:?}: {} matches in {:?}", found.results.matches.len(), started.elapsed());
        }
        std::fs::remove_dir_all(&list.root).unwrap();
    }
}
