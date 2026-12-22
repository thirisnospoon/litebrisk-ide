//! The code cells of a notebook as one Python text, for the language server: names, imports
//! and types of a cell are known in the cells after it. What is not Python (`%magic`,
//! `!shell`, `name?`) is replaced line by line, and a cell that ends inside a bracket or a
//! string is closed, so an unfinished cell does not break the ones after it.

use std::ops::Range;

/// A line and a column in characters, both 0-based.
pub type Pos = (usize, usize);

/// What IPython defines in every cell.
const PREAMBLE: &str = "from IPython import get_ipython\nfrom IPython.display import display\n";

/// Stands for a value only the running kernel knows; type checkers see `Any`.
const UNKNOWN: &str = "globals()[\"\"]";

/// Cell magics whose body is Python running in the notebook's namespace.
const PYTHON_MAGICS: &[&str] = &["time", "timeit", "capture", "prun"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    Same,
    /// The code from this column on, moved left by `by`.
    From { col: usize, by: usize },
    /// The code before this column; the rest was replaced.
    Until(usize),
    Replaced,
}

#[derive(Debug)]
struct Span {
    id: u64,
    /// The text's line that holds the cell's first line.
    first: usize,
    lines: Vec<Line>,
    /// Length of the last line, in characters.
    last_len: usize,
}

#[derive(Debug, Default)]
pub struct CodeDoc {
    text: String,
    cells: Vec<Span>,
}

/// Where the scanner is inside a cell's Python.
#[derive(Default)]
struct Scan {
    brackets: Vec<char>,
    /// The quote of an open triple-quoted string.
    string: Option<char>,
    /// The line ended with a backslash.
    continued: bool,
    /// Indentation of a line that ended with `:` and has no body yet.
    header: Option<usize>,
}

impl Scan {
    fn at_statement(&self) -> bool {
        self.brackets.is_empty() && self.string.is_none() && !self.continued
    }

    fn line(&mut self, line: &str) {
        let c: Vec<char> = line.chars().collect();
        let starts_statement = self.at_statement();
        self.continued = false;
        let mut last = None;
        let mut i = 0;
        while i < c.len() {
            if let Some(q) = self.string {
                if c[i] == '\\' {
                    i += 2;
                } else if c[i] == q && c.get(i + 1) == Some(&q) && c.get(i + 2) == Some(&q) {
                    self.string = None;
                    last = Some(q);
                    i += 3;
                } else {
                    i += 1;
                }
                continue;
            }
            match c[i] {
                '#' => break,
                q @ ('"' | '\'') if c.get(i + 1) == Some(&q) && c.get(i + 2) == Some(&q) => {
                    self.string = Some(q);
                    i += 3;
                    continue;
                }
                q @ ('"' | '\'') => {
                    // A string of one line ends with it at the latest.
                    i += 1;
                    while i < c.len() && c[i] != q {
                        i += if c[i] == '\\' { 2 } else { 1 };
                    }
                    last = Some(q);
                }
                b @ ('(' | '[' | '{') => {
                    self.brackets.push(b);
                    last = Some(b);
                }
                b @ (')' | ']' | '}') => {
                    self.brackets.pop();
                    last = Some(b);
                }
                '\\' if i + 1 == c.len() => self.continued = true,
                ch if ch.is_whitespace() => {}
                ch => last = Some(ch),
            }
            i += 1;
        }
        if last == Some(':') && self.at_statement() {
            // The indentation of the statement; a header over several lines keeps its own.
            self.header = Some(if starts_statement { indent(&c) } else { self.header.unwrap_or(0) });
        } else if last.is_some() || self.string.is_some() {
            self.header = None;
        }
    }

    /// What ends the cell's open strings, brackets and block.
    fn closers(&self) -> String {
        let mut s: String = self.string.map(|q| q.to_string().repeat(3)).unwrap_or_default();
        s.extend(self.brackets.iter().rev().map(|b| match b {
            '(' => ')',
            '[' => ']',
            _ => '}',
        }));
        if let Some(n) = self.header {
            s = format!("{}pass", " ".repeat(n + 1));
        }
        s
    }
}

fn indent(c: &[char]) -> usize {
    c.iter().take_while(|c| **c == ' ' || **c == '\t').count()
}

fn is_name(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// `name = !command` or `name = %magic`: the column after `= `.
fn magic_assignment(c: &[char]) -> Option<usize> {
    let eq = c.iter().position(|c| *c == '=')?;
    let target_ok = c[..eq].iter().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ',' | ' ' | '\t' | '(' | ')' | '*'));
    let value = eq + 1 + indent(&c[eq + 1..]);
    let magic = match c.get(value)? {
        '!' => true,
        '%' => c.get(value + 1).is_some_and(|c| c.is_alphabetic()),
        _ => false,
    };
    (target_ok && c[..eq].iter().any(|c| c.is_alphanumeric()) && magic).then_some(value)
}

/// `%time statement`, `%timeit -n 10 statement`: the column of the statement.
fn timed_statement(c: &[char], start: usize) -> Option<usize> {
    let end_of = |from: usize| c[from..].iter().position(|c| c.is_whitespace()).map_or(c.len(), |n| from + n);
    let mut at = end_of(start);
    if !matches!(c[start..at].iter().collect::<String>().as_str(), "%time" | "%timeit") {
        return None;
    }
    loop {
        at += c[at..].iter().take_while(|c| c.is_whitespace()).count();
        if at >= c.len() {
            return None;
        }
        // Options: `-n 10`, `-r5`, `-q`; a statement does not start with `-` and a letter
        // followed by a digit or a space.
        let option = c[at] == '-' && c.get(at + 1).is_some_and(|c| "nrtcpqo".contains(*c)) && c.get(at + 2).is_none_or(|c| c.is_whitespace() || c.is_ascii_digit());
        if !option {
            return Some(at);
        }
        let takes_number = "nrp".contains(c[at + 1]) && c.get(at + 2).is_none_or(|c| c.is_whitespace());
        at = end_of(at);
        if takes_number {
            at += c[at..].iter().take_while(|c| c.is_whitespace()).count();
            at = end_of(at);
        }
    }
}

/// The Python for one line that starts a statement; None when it is Python already.
fn replacement(line: &str) -> Option<(String, Line)> {
    let c: Vec<char> = line.chars().collect();
    let start = indent(&c);
    let pad: String = c[..start].iter().collect();
    let first = c.get(start)?;
    if *first == '%' {
        if let Some(at) = timed_statement(&c, start) {
            return Some((pad + &c[at..].iter().collect::<String>(), Line::From { col: at, by: at - start }));
        }
    }
    if matches!(first, '%' | '!' | '?') {
        return Some((pad + "pass", Line::Replaced));
    }
    if let Some(at) = magic_assignment(&c) {
        return Some((c[..at].iter().collect::<String>() + UNKNOWN, Line::Until(at)));
    }
    // `name?` and `name??` ask for help; a `?` inside a string or a comment does not.
    let trimmed = line.trim();
    if trimmed.ends_with('?') && !trimmed.contains(['"', '\'', '#']) {
        return Some((pad + "pass", Line::Replaced));
    }
    None
}

impl CodeDoc {
    /// The text of these code cells, in their order; each with the id positions come back with.
    pub fn of<'a>(cells: impl IntoIterator<Item = (u64, &'a str)>) -> CodeDoc {
        let mut doc = CodeDoc { text: PREAMBLE.to_string(), cells: Vec::new() };
        let mut row = PREAMBLE.lines().count();
        for (id, source) in cells {
            let first = row;
            let mut lines = Vec::new();
            let mut scan = Scan::default();
            // `Some(false)`: this cell's magic runs its body elsewhere (`%%bash`, `%%html`).
            let mut magic: Option<bool> = None;
            let mut started = false;
            // The lines a shell command continues on with a backslash.
            let mut shell = false;
            for line in source.split('\n') {
                let trimmed = line.trim();
                let mut put = None;
                if !started && trimmed.starts_with("%%") {
                    let mut words = trimmed[2..].split_whitespace();
                    let python = words.next().is_some_and(|w| PYTHON_MAGICS.contains(&w));
                    magic = Some(python);
                    // `%%capture out` stores the output in `out`.
                    let name = words.find(|w| !w.starts_with('-')).filter(|w| trimmed.starts_with("%%capture") && is_name(w));
                    put = Some((name.map_or("pass".into(), |n| format!("{n} = {UNKNOWN}")), Line::Replaced));
                } else if magic == Some(false) || shell {
                    put = Some((String::new(), Line::Replaced));
                } else if scan.at_statement() {
                    put = replacement(line);
                }
                started |= !trimmed.is_empty();
                shell = trimmed.ends_with('\\') && matches!(put, Some((_, Line::Replaced | Line::Until(_)))) && magic != Some(false);
                let (code, kind) = put.unwrap_or_else(|| (line.to_string(), Line::Same));
                scan.line(&code);
                doc.text += &code;
                doc.text.push('\n');
                lines.push(kind);
            }
            doc.text += &scan.closers();
            doc.text.push('\n');
            row += lines.len() + 1;
            let last_len = source.rsplit('\n').next().unwrap_or_default().chars().count();
            doc.cells.push(Span { id, first, lines, last_len });
        }
        doc
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Where a cell's position is in the text; None where the text has something else
    /// (inside a magic or a shell command).
    pub fn to_doc(&self, id: u64, (line, col): Pos) -> Option<Pos> {
        let s = self.cells.iter().find(|s| s.id == id)?;
        let col = match *s.lines.get(line)? {
            Line::Same => col,
            Line::From { col: from, by } if col >= from => col - by,
            Line::Until(end) if col < end => col,
            _ => return None,
        };
        Some((s.first + line, col))
    }

    fn span_at(&self, line: usize) -> Option<&Span> {
        let i = self.cells.partition_point(|s| s.first <= line).checked_sub(1)?;
        Some(&self.cells[i])
    }

    /// The cell and its position for a position in the text; None outside the cells and
    /// where the cell has something else. The end of a cell stands for what closes it.
    pub fn to_cell(&self, (line, col): Pos) -> Option<(u64, Pos)> {
        let s = self.span_at(line)?;
        let row = line - s.first;
        let col = match s.lines.get(row) {
            None => return Some((s.id, (s.lines.len() - 1, s.last_len))),
            Some(Line::Same) => col,
            Some(Line::From { by, .. }) => col + by,
            Some(Line::Until(end)) if col < *end => col,
            Some(_) => return None,
        };
        Some((s.id, (row, col)))
    }

    /// [`Self::to_cell`] for a range that starts in a cell; it ends with the cell at the latest.
    pub fn range_to_cell(&self, r: Range<Pos>) -> Option<(u64, Range<Pos>)> {
        let (id, start) = self.to_cell(r.start)?;
        let end = match self.to_cell(r.end) {
            Some((e, end)) if e == id => end,
            _ => {
                let s = self.cells.iter().find(|s| s.id == id)?;
                (s.lines.len() - 1, s.last_len)
            }
        };
        Some((id, start..end.max(start)))
    }

    /// An edit the language server adds to a completion in cell `id` (an import), as an edit
    /// of that cell: a cell stays complete on its own, and no other cell changes unseen. None
    /// when it is not an import and belongs elsewhere.
    pub fn import_edit(&self, id: u64, r: Range<Pos>, new_text: &str) -> Option<(Range<Pos>, String)> {
        if let Some((cell, range)) = self.range_to_cell(r.clone()).filter(|(cell, _)| *cell == id) {
            debug_assert_eq!(cell, id);
            return Some((range, new_text.to_string()));
        }
        if r.start != r.end {
            return None;
        }
        let new = new_text.trim();
        let import = if new.starts_with("import ") || new.starts_with("from ") {
            new.to_string()
        } else {
            // `, Name` added to `from module import Other` in another cell.
            let name = new.trim_matches([',', ' ']);
            let above: Vec<&str> = self.text.lines().take(r.start.0 + 1).collect();
            let from = above.iter().rev().find(|l| l.trim_start().starts_with("from "))?.trim_start();
            let (module, _) = from.strip_prefix("from ")?.split_once(" import")?;
            if !name.split(" as ").all(is_name) {
                return None;
            }
            format!("from {module} import {name}")
        };
        let s = self.cells.iter().find(|s| s.id == id)?;
        // After a cell magic: it has to stay the cell's first line.
        let at = self.text.lines().skip(s.first).zip(&s.lines).position(|(l, k)| !(l.trim().is_empty() || *k == Line::Replaced)).unwrap_or(0);
        Some(((at, 0)..(at, 0), import + "\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of one cell in the document, without the preamble.
    fn one(cell: &str) -> String {
        CodeDoc::of([(1, cell)]).text().strip_prefix(PREAMBLE).unwrap().to_string()
    }

    #[test]
    fn positions_go_both_ways() {
        let d = CodeDoc::of([(7, "import os\nx = 1"), (3, ""), (9, "y = 'жук🐛'; x")]);
        assert_eq!(d.text().lines().skip(2).collect::<Vec<_>>(), ["import os", "x = 1", "", "", "", "y = 'жук🐛'; x", ""]);
        assert_eq!(d.to_doc(7, (1, 4)), Some((3, 4)));
        assert_eq!(d.to_doc(9, (0, 12)), Some((7, 12)));
        assert_eq!(d.to_cell((7, 12)), Some((9, (0, 12))));
        assert_eq!(d.to_cell((5, 0)), Some((3, (0, 0))));
        assert_eq!(d.to_cell((0, 3)), None, "the preamble belongs to no cell");
        assert_eq!(d.to_cell((4, 0)), Some((7, (1, 5))), "what closes a cell is its end");
        assert_eq!(d.to_doc(1, (0, 0)), None);
        assert_eq!(d.to_doc(7, (5, 0)), None);
        assert_eq!(d.range_to_cell((3, 0)..(7, 1)), Some((7, (1, 0)..(1, 5))), "a range stays in its cell");
        assert_eq!(CodeDoc::of([]).to_cell((9, 0)), None);
    }

    #[test]
    fn magics_become_python() {
        assert_eq!(one("%matplotlib inline\nx = 1"), "pass\nx = 1\n\n");
        assert_eq!(one("if a:\n    !ls {a}\n\t%cd .."), "if a:\n    pass\n\tpass\n\n");
        assert_eq!(one("files = !ls\nfiles[0]"), "files = globals()[\"\"]\nfiles[0]\n\n");
        assert_eq!(one("a.b = %env HOME"), "a.b = globals()[\"\"]\n\n");
        assert_eq!(one("os.path?"), "pass\n\n");
        assert_eq!(one("?os"), "pass\n\n");
        assert_eq!(one("!pip install a \\\n   b\nx"), "pass\n\nx\n\n");
        assert_eq!(one("%%bash\nls | wc\necho \"("), "pass\n\n\n\n");
        assert_eq!(one("\n%%time\nx = f()"), "\npass\nx = f()\n\n");
        assert_eq!(one("%%capture --no-stderr out\nx = 1"), "out = globals()[\"\"]\nx = 1\n\n");
        // Python that only looks like one.
        for same in ["x = 5 %y", "x = a % b", "s = 'really?'", "x = 1  # why?", "a != b", "f(a=1, b=2)", "x = (a\n  %b)", "q = \"\"\"\n%s ?\n!x\n\"\"\"", "y = 1 + \\\n  %z"] {
            assert_eq!(one(same), format!("{same}\n\n"), "{same}");
        }
    }

    #[test]
    fn columns_in_magics() {
        let d = CodeDoc::of([(1, "  %time foo(x)\n%timeit -n 10 -r3 -q bar(y)\nout = !ls -l\n%cd x")]);
        let lines: Vec<&str> = d.text().lines().skip(2).collect();
        assert_eq!(lines, ["  foo(x)", "bar(y)", "out = globals()[\"\"]", "pass", ""]);
        assert_eq!(d.to_doc(1, (0, 12)), Some((2, 6)));
        assert_eq!(d.to_cell((2, 6)), Some((1, (0, 12))));
        assert_eq!(d.to_doc(1, (0, 4)), None);
        assert_eq!(d.to_doc(1, (1, 21)), Some((3, 0)));
        assert_eq!(d.to_doc(1, (2, 1)), Some((4, 1)));
        assert_eq!(d.to_doc(1, (2, 9)), None);
        assert_eq!(d.to_cell((4, 9)), None);
        assert_eq!(d.to_doc(1, (3, 1)), None);
        assert_eq!(one("%time"), "pass\n\n");
        assert_eq!(one("%timeit -n 10"), "pass\n\n");
        assert_eq!(one("%time -x"), "-x\n\n");
    }

    #[test]
    fn an_unfinished_cell_ends_with_itself() {
        assert_eq!(one("x = foo(["), "x = foo([\n])\n");
        assert_eq!(one("x = '''a ( b"), "x = '''a ( b\n'''\n");
        assert_eq!(one("f(\"\"\"a"), "f(\"\"\"a\n\"\"\")\n");
        assert_eq!(one("x = 'a (\ny"), "x = 'a (\ny\n\n");
        assert_eq!(one("def f():"), "def f():\n pass\n");
        assert_eq!(one("if x:\n\tfor a in b:  # c\n\n"), "if x:\n\tfor a in b:  # c\n\n\n  pass\n");
        assert_eq!(one("def f(\n  a,\n):"), "def f(\n  a,\n):\n pass\n");
        assert_eq!(one("def f():\n    '''doc'''"), "def f():\n    '''doc'''\n\n");
        assert_eq!(one("x = {1: 2,\n3:"), "x = {1: 2,\n3:\n}\n");
        assert_eq!(one(")))"), ")))\n\n");
        assert_eq!(one("x = 'a\\"), "x = 'a\\\n\n");
    }

    #[test]
    fn imports_go_into_the_cell() {
        let d = CodeDoc::of([(1, "from json import loads"), (2, "%%time\ndumps"), (3, "import re\nPath")]);
        let at = |c: usize, l: usize| (l, c)..(l, c);
        assert_eq!(d.import_edit(3, at(0, 0), "from pathlib import Path\n"), Some((at(0, 0), "from pathlib import Path\n".into())));
        // Into an import of another cell: that cell stays as it is.
        assert_eq!(d.import_edit(2, at(22, 2), ", dumps"), Some((at(0, 1), "from json import dumps\n".into())));
        assert_eq!(d.import_edit(1, at(22, 2), ", dumps"), Some((at(22, 0), ", dumps".into())));
        assert_eq!(d.import_edit(3, at(31, 1), ", HTML"), Some((at(0, 0), "from IPython.display import HTML\n".into())));
        assert_eq!(d.import_edit(3, at(3, 2), "nonsense("), None);
        assert_eq!(d.import_edit(3, (2, 0)..(2, 4), "import x"), None);
    }

    #[test]
    fn a_big_notebook() {
        let cell = "x = [1, 2]\n".repeat(50);
        let d = CodeDoc::of((0..2000).map(|i| (i, cell.as_str())));
        assert_eq!(d.to_cell(d.to_doc(1999, (49, 3)).unwrap()), Some((1999, (49, 3))));
    }
}
