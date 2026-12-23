//! Editing Markdown tables: finding the table around a line, its cells, columns lined up by
//! the width of the characters on screen, rows and columns added, moved and removed, and rows
//! copied from a spreadsheet or a CSV file made into a table.
//!
//! Cells are split as GitHub does it: a `|` ends a cell wherever it stands, in `code` too,
//! unless a backslash is before it.

use crate::Align;
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

/// A table is looked for this many lines around the caret at most.
const MAX_LINES: usize = 5_000;
/// Cells are padded up to this width; longer ones stick out instead of making every line of
/// the table as long as they are.
const MAX_PAD: usize = 100;
/// A pasted text of more cells than this stays text.
const MAX_PASTED: usize = 50_000;

/// The indent and the quote marks (`> `) before a row.
fn prefix(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t', '>']).len()]
}

/// The text of the cells of a row, as byte ranges of `line` without the spaces around.
pub fn cells(line: &str) -> Vec<Range<usize>> {
    let start = prefix(line).len();
    let end = line.trim_end().len().max(start);
    let mut out = Vec::new();
    let mut from = start;
    let mut escaped = false;
    for (i, c) in line[start..end].char_indices() {
        let at = start + i;
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '|' {
            // The pipe a row begins with opens its first cell.
            if at > start {
                out.push(trimmed(line, from..at));
            }
            from = at + 1;
        }
    }
    if from < end {
        out.push(trimmed(line, from..end));
    }
    out
}

/// An empty cell's text is one space in, where typing starts.
fn trimmed(line: &str, r: Range<usize>) -> Range<usize> {
    let s = &line[r.clone()];
    let t = s.trim();
    if t.is_empty() {
        let at = r.start + usize::from(s.starts_with(' '));
        return at..at;
    }
    let start = r.start + (s.len() - s.trim_start().len());
    start..start + t.len()
}

fn has_pipe(line: &str) -> bool {
    let mut escaped = false;
    line.chars().any(|c| {
        let pipe = c == '|' && !escaped;
        escaped = c == '\\' && !escaped;
        pipe
    })
}

/// The alignments of a `|:--|--:|` row.
fn delimiter(line: &str) -> Option<Vec<Align>> {
    if !line.contains('-') || !has_pipe(line) && !line.contains(':') {
        return None;
    }
    cells(line)
        .into_iter()
        .map(|r| {
            let c = &line[r];
            let dashes = c.strip_prefix(':').unwrap_or(c);
            let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
            if dashes.is_empty() || dashes.bytes().any(|b| b != b'-') {
                return None;
            }
            Some(match (c.starts_with(':'), c.len() > 1 && c.ends_with(':')) {
                (true, true) => Align::Center,
                (true, false) => Align::Left,
                (false, true) => Align::Right,
                (false, false) => Align::None,
            })
        })
        .collect()
}

/// The lines of the table that line `at` is in: its header, the line of dashes and its rows.
/// `line` gives a line of the text of `count` lines. Whether the place is in a code block is
/// for the caller to know ([`fence_after`]).
pub fn find(count: usize, at: usize, line: impl Fn(usize) -> String) -> Option<Range<usize>> {
    if at >= count || !has_pipe(&line(at)) {
        return None;
    }
    let mut first = at;
    while first > 0 && at - first < MAX_LINES && has_pipe(&line(first - 1)) {
        first -= 1;
    }
    let mut end = at + 1;
    while end < count && end - at < MAX_LINES && has_pipe(&line(end)) {
        end += 1;
    }
    // The header is the line right above the dashes; lines with pipes before it are text.
    let dashes = (first + 1..end).find(|&l| delimiter(&line(l)).is_some_and(|d| d.len() == cells(&line(l - 1)).len()))?;
    (at + 1 >= dashes).then_some(dashes - 1..end)
}

/// The code fence that is open after `line`, given the one open before it: its character and
/// length.
pub fn fence_after(open: Option<(char, usize)>, line: &str) -> Option<(char, usize)> {
    let t = line.trim_start_matches([' ', '\t', '>']);
    let c = match t.chars().next() {
        Some(c @ ('`' | '~')) => c,
        _ => return open,
    };
    let n = t.chars().take_while(|x| *x == c).count();
    match open {
        Some((o, len)) if c == o && n >= len && t[n..].trim().is_empty() => None,
        Some(_) => open,
        None if n >= 3 && !(c == '`' && t[n..].contains('`')) => Some((c, n)),
        None => None,
    }
}

/// Where a key goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Tab: the next cell, the next row's first one, a new row at the end.
    Next,
    /// Shift+Tab.
    Previous,
    /// Enter: the cell below, a new row at the end; from an empty last row, out of the table.
    Down,
}

/// What the menus of a table's handles do. Rows count from the header's 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    InsertRow(usize),
    DeleteRow(usize),
    /// Swaps the row with the one below it.
    SwapRows(usize),
    InsertColumn(usize),
    DeleteColumn(usize),
    /// Swaps the column with the one on its right.
    SwapColumns(usize),
    Align(usize, Align),
}

/// A table's text in cells. Row 0 is the header.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    prefix: String,
    aligns: Vec<Align>,
    rows: Vec<Vec<String>>,
}

/// Lines written anew, and the cell to go to: its line among them and its text in that line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edited {
    pub lines: Vec<String>,
    pub caret: (usize, Range<usize>),
}

fn pad(text: &str, width: usize, align: Align) -> String {
    let room = width.saturating_sub(text.width());
    let (l, r) = match align {
        Align::Right => (room, 0),
        Align::Center => (room / 2, room - room / 2),
        Align::None | Align::Left => (0, room),
    };
    format!("{}{text}{}", " ".repeat(l), " ".repeat(r))
}

/// Text put in a cell: one line, and no `|` that would end the cell.
pub fn cell_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut escaped = false;
    for (i, l) in s.trim().lines().enumerate() {
        if i > 0 {
            out.push_str("<br>");
        }
        for c in l.trim_end().chars() {
            if c == '|' && !escaped {
                out.push('\\');
            }
            escaped = c == '\\' && !escaped;
            out.push(if c == '\t' { ' ' } else { c });
        }
    }
    // A backslash at the end would take the cell's pipe with it.
    if escaped {
        out.push('\\');
    }
    out
}

impl Table {
    /// Reads the lines that [`find`] gave.
    pub fn parse(lines: &[String]) -> Option<Table> {
        let aligns = delimiter(lines.get(1)?)?;
        let row = |l: &String| cells(l).into_iter().map(|r| l[r].to_string()).collect::<Vec<_>>();
        let mut rows = vec![row(&lines[0])];
        rows.extend(lines[2..].iter().map(row));
        for r in &mut rows {
            // Cells past the header's are kept: they are the user's text.
            r.resize(r.len().max(aligns.len()), String::new());
        }
        Some(Table { prefix: prefix(&lines[0]).to_string(), aligns, rows })
    }

    /// A table of rows from a spreadsheet, the first one as the header.
    pub fn from_rows(rows: &[Vec<String>], prefix: &str) -> Option<Table> {
        let columns = rows.iter().map(Vec::len).max().filter(|n| *n > 0)?;
        let rows = rows
            .iter()
            .map(|r| {
                let mut r: Vec<String> = r.iter().map(|c| cell_text(c)).collect();
                r.resize(columns, String::new());
                r
            })
            .collect();
        Some(Table { prefix: prefix.to_string(), aligns: vec![Align::None; columns], rows })
    }

    pub fn columns(&self) -> usize {
        self.aligns.len()
    }

    pub fn rows(&self) -> usize {
        self.rows.len()
    }

    pub fn align(&self, column: usize) -> Align {
        self.aligns.get(column).copied().unwrap_or(Align::None)
    }

    fn widths(&self) -> Vec<usize> {
        (0..self.columns())
            .map(|c| self.rows.iter().map(|r| r[c].width()).filter(|w| *w <= MAX_PAD).max().unwrap_or(MAX_PAD).max(3))
            .collect()
    }

    fn row_line(&self, row: &[String], widths: &[usize]) -> (String, Vec<Range<usize>>) {
        let mut out = format!("{}|", self.prefix);
        let mut at = Vec::with_capacity(row.len());
        for (c, text) in row.iter().enumerate() {
            out.push(' ');
            let cell = pad(text, widths.get(c).copied().unwrap_or(0), self.align(c));
            let lead = if text.is_empty() { 0 } else { cell.len() - cell.trim_start().len() };
            at.push(out.len() + lead..out.len() + lead + text.len());
            out.push_str(&cell);
            out.push_str(" |");
        }
        (out, at)
    }

    /// The table's lines with its columns lined up.
    pub fn lines(&self) -> Vec<String> {
        let widths = self.widths();
        let mut out = Vec::with_capacity(self.rows.len() + 1);
        for (i, r) in self.rows.iter().enumerate() {
            out.push(self.row_line(r, &widths).0);
            if i == 0 {
                let mut l = format!("{}|", self.prefix);
                for (w, a) in widths.iter().zip(&self.aligns) {
                    let (left, right) = (matches!(a, Align::Left | Align::Center), matches!(a, Align::Right | Align::Center));
                    l.push_str(if left { " :" } else { " " });
                    l.push_str(&"-".repeat(w - usize::from(left) - usize::from(right)));
                    l.push_str(if right { ": |" } else { " |" });
                }
                out.push(l);
            }
        }
        out
    }

    /// The lines, with the caret in a cell.
    pub fn at(&self, row: usize, column: usize) -> Edited {
        let row = row.min(self.rows.len() - 1);
        let (_, cells) = self.row_line(&self.rows[row], &self.widths());
        let cell = cells[column.min(cells.len() - 1)].clone();
        Edited { lines: self.lines(), caret: (if row == 0 { 0 } else { row + 1 }, cell) }
    }

    /// The next place of the caret, with a row added where the key asks for one. None: Enter in
    /// an empty last row leaves the table; that row goes.
    pub fn step(&mut self, row: usize, column: usize, step: Step) -> Option<Edited> {
        let (n, last) = (self.columns(), self.rows.len() - 1);
        let (row, column) = match step {
            Step::Next if column + 1 < n => (row, column + 1),
            Step::Next => (row + 1, 0),
            Step::Previous if column > 0 => (row, column - 1),
            Step::Previous if row > 0 => (row - 1, n - 1),
            Step::Previous => (0, 0),
            Step::Down if row > 0 && row == last && self.rows[row].iter().all(String::is_empty) => {
                self.rows.pop();
                return None;
            }
            Step::Down if row == last => (row + 1, 0),
            Step::Down => (row + 1, column),
        };
        if row > last {
            self.rows.push(vec![String::new(); n]);
        }
        Some(self.at(row, column))
    }

    /// Whether the operation is possible here (its menu entry is greyed out otherwise).
    pub fn allows(&self, op: Op) -> bool {
        let (rows, columns) = (self.rows.len(), self.columns());
        match op {
            // The header stays the first row.
            Op::InsertRow(r) => (1..=rows).contains(&r),
            Op::DeleteRow(r) => (1..rows).contains(&r),
            Op::SwapRows(r) => r > 0 && r + 1 < rows,
            Op::InsertColumn(c) => c <= columns,
            Op::DeleteColumn(c) => columns > 1 && c < columns,
            Op::SwapColumns(c) => c + 1 < columns,
            Op::Align(c, _) => c < columns,
        }
    }

    /// Does `op`; `caret` is the row and column the caret is in.
    pub fn apply(&mut self, op: Op, caret: (usize, usize)) -> Option<Edited> {
        if !self.allows(op) {
            return None;
        }
        let (mut row, mut column) = caret;
        let swapped = |at: usize, a: usize| if at == a { a + 1 } else if at == a + 1 { a } else { at };
        match op {
            Op::InsertRow(r) => {
                self.rows.insert(r, vec![String::new(); self.columns()]);
                (row, column) = (r, 0);
            }
            Op::DeleteRow(r) => {
                self.rows.remove(r);
            }
            Op::SwapRows(r) => {
                self.rows.swap(r, r + 1);
                row = swapped(row, r);
            }
            Op::InsertColumn(c) => {
                self.aligns.insert(c, Align::None);
                self.rows.iter_mut().for_each(|r| r.insert(c, String::new()));
                column = c;
            }
            Op::DeleteColumn(c) => {
                self.aligns.remove(c);
                self.rows.iter_mut().for_each(|r| {
                    r.remove(c);
                });
                column = column.min(self.columns() - 1);
            }
            Op::SwapColumns(c) => {
                self.aligns.swap(c, c + 1);
                self.rows.iter_mut().for_each(|r| r.swap(c, c + 1));
                column = swapped(column, c);
            }
            Op::Align(c, a) => self.aligns[c] = a,
        }
        Some(self.at(row, column))
    }

    /// Writes copied cells over the table from a cell on; rows and columns are added for them.
    pub fn paste(&mut self, row: usize, column: usize, rows: &[Vec<String>]) -> Edited {
        let columns = column + rows.iter().map(Vec::len).max().unwrap_or(0);
        if columns > self.columns() {
            self.aligns.resize(columns, Align::None);
        }
        self.rows.resize(self.rows.len().max(row + rows.len()), Vec::new());
        let n = self.columns();
        self.rows.iter_mut().for_each(|r| r.resize(r.len().max(n), String::new()));
        for (i, r) in rows.iter().enumerate() {
            for (j, text) in r.iter().enumerate() {
                self.rows[row + i][column + j] = cell_text(text);
            }
        }
        let last = rows.last().map_or(0, Vec::len).max(1);
        self.at(row + rows.len().max(1) - 1, column + last - 1)
    }
}

/// The row of a table's `line` (the dashes count as the header) and the cell at byte `at`.
pub fn cell_at(line: usize, text: &str, at: usize) -> (usize, usize) {
    let cells = cells(text);
    let column = cells.iter().rposition(|c| {
        // A cell begins after its pipe, before its text.
        let start = text[..c.start].trim_end().len();
        at >= start
    });
    (line.saturating_sub(1), column.unwrap_or(0))
}

/// The rows of a text copied from a spreadsheet (tabs) or a CSV file. None for a text that is
/// not certainly a table: every row must have the same number of cells, and commas followed
/// by a space are prose.
pub fn copied_rows(text: &str) -> Option<Vec<Vec<String>>> {
    let text = text.trim_end_matches(['\n', '\r']);
    if text.trim().is_empty() || text.len() > 4 << 20 {
        return None;
    }
    let tabs = text.contains('\t');
    let delimiter = if tabs { b'\t' } else { tabular::detect_delimiter(text) };
    if delimiter == b'|' {
        return None; // A Markdown table, most likely.
    }
    let table = tabular::Table::parse(text.into(), delimiter).ok()?;
    if table.columns() < 2 || table.len().saturating_mul(table.columns()) > MAX_PASTED {
        return None;
    }
    let rows: Vec<Vec<String>> = (0..table.len()).map(|r| table.fields(r).map(|f| table.value(f).into_owned()).collect()).collect();
    let even = rows.iter().all(|r| r.len() == table.columns());
    let prose = |r: &Vec<String>| r.iter().skip(1).any(|c| c.starts_with(' '));
    let sure = if tabs {
        // Indented code has its tabs in front.
        even && !text.starts_with('\t') || rows.len() > 1 && even && rows.iter().any(|r| !r[0].is_empty())
    } else {
        even && rows.len() > 1 && !rows.iter().any(prose)
    };
    sure.then_some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(str::to_string).collect()
    }

    fn table(s: &str) -> Table {
        Table::parse(&lines(s)).unwrap()
    }

    fn find_in(s: &str, at: usize) -> Option<Range<usize>> {
        let l = lines(s);
        find(l.len(), at, |i| l[i].clone())
    }

    #[test]
    fn cells_are_split_as_on_github() {
        let of = |s: &str| cells(s).into_iter().map(|r| s[r].to_string()).collect::<Vec<_>>();
        assert_eq!(of("| a | b |"), ["a", "b"]);
        assert_eq!(of("a | b"), ["a", "b"]);
        assert_eq!(of(r"| a \| b | `x \| y` |"), [r"a \| b", r"`x \| y`"]);
        assert_eq!(of("| `a|b` |"), ["`a", "b`"], "code does not protect a pipe");
        assert_eq!(of(r"| a \\| b |"), [r"a \\", "b"], "an escaped backslash escapes nothing");
        assert_eq!(of("|  |x|"), ["", "x"]);
        assert_eq!(of("> | a |"), ["a"]);
        assert_eq!(of("||"), [""]);
        assert!(of("").is_empty());
    }

    #[test]
    fn finds_only_tables() {
        let s = "text | pipe\n| a | b |\n|---|:-:|\n| 1 | 2 |\n\n| no | dashes |\n";
        assert_eq!(find_in(s, 0), None);
        for at in 1..4 {
            assert_eq!(find_in(s, at), Some(1..4), "{at}");
        }
        assert_eq!(find_in(s, 4), None);
        assert_eq!(find_in(s, 5), None);
        assert_eq!(find_in("| a |\n|---|---|\n", 0), None, "the dashes have other columns");
        assert_eq!(find_in("a\n---\n", 0), None, "a heading");
        assert_eq!(find_in("", 0), None);
    }

    #[test]
    fn fences() {
        let after = |s: &str| s.lines().fold(None, fence_after);
        assert_eq!(after("```py\nx"), Some(('`', 3)));
        assert_eq!(after("```py\nx\n```\n"), None);
        assert_eq!(after("~~~~\n```\n~~~\n"), Some(('~', 4)));
        assert_eq!(after("```a``` text\n"), None, "inline code");
        assert_eq!(after("> ```\n"), Some(('`', 3)));
    }

    #[test]
    fn lines_up_wide_characters() {
        let t = table("|name|n|x|\n|:-|-:|:-:|\n|日本|1|a|\n|Київ 🎉|100|bb|\n|e\u{301}|7||");
        assert_eq!(
            t.lines(),
            ["| name    |   n |  x  |", "| :------ | --: | :-: |", "| 日本    |   1 |  a  |", "| Київ 🎉 | 100 | bb  |", "| e\u{301}       |   7 |     |"]
        );
        // Lined up is a fixed point.
        assert_eq!(table(&t.lines().join("\n")).lines(), t.lines());
    }

    #[test]
    fn nothing_is_lost() {
        let t = table("  | a | b |\n|--|--|\n| 1 |\n| 1 | 2 | extra |");
        assert_eq!(t.lines(), ["  | a   | b   |", "  | --- | --- |", "  | 1   |     |", "  | 1   | 2   | extra |"]);
        let long = "x".repeat(300);
        let t = table(&format!("|a|b|\n|-|-|\n|{long}|1|\n|y|2|"));
        assert!(t.lines()[0].len() < 130 && t.lines()[2].contains(&long));
    }

    #[test]
    fn keys_move_and_add_rows() {
        let mut t = table("| a | b |\n|---|---|\n| 1 | 2 |");
        let e = t.step(0, 0, Step::Next).unwrap();
        assert_eq!((e.caret.0, &e.lines[0][e.caret.1]), (0, "b"));
        let e = t.step(0, 1, Step::Next).unwrap();
        assert_eq!((e.caret.0, &e.lines[2][e.caret.1]), (2, "1"));
        let e = t.step(1, 1, Step::Next).unwrap();
        assert_eq!((e.lines.len(), e.caret), (4, (3, 2..2)));
        // Enter in the empty row at the end leaves the table.
        assert_eq!(t.step(2, 0, Step::Down), None);
        assert_eq!(t.rows(), 2);
        let e = t.step(0, 1, Step::Down).unwrap();
        assert_eq!((e.caret.0, &e.lines[2][e.caret.1]), (2, "2"));
        let e = t.step(1, 0, Step::Previous).unwrap();
        assert_eq!((e.caret.0, &e.lines[0][e.caret.1]), (0, "b"));
        assert_eq!(t.step(0, 0, Step::Previous).unwrap().caret.0, 0);
        // A table with a header only gets its first row.
        let mut t = table("| a |\n|---|");
        assert_eq!(t.step(0, 0, Step::Down).unwrap().caret, (2, 2..2));
    }

    #[test]
    fn rows_and_columns() {
        let mut t = table("| a | b |\n|:--|--:|\n| 1 | 2 |\n| 3 | 4 |");
        assert!(!t.allows(Op::DeleteRow(0)) && !t.allows(Op::InsertRow(0)) && !t.allows(Op::SwapRows(0)) && !t.allows(Op::SwapRows(2)));
        let e = t.apply(Op::SwapColumns(0), (1, 0)).unwrap();
        assert_eq!(e.lines, ["|   b | a   |", "| --: | :-- |", "|   2 | 1   |", "|   4 | 3   |"]);
        assert_eq!(&e.lines[2][e.caret.1], "1", "the caret goes with its column");
        t.apply(Op::SwapRows(1), (1, 0)).unwrap();
        t.apply(Op::Align(0, Align::Center), (1, 0)).unwrap();
        t.apply(Op::InsertColumn(2), (1, 0)).unwrap();
        t.apply(Op::InsertRow(3), (1, 0)).unwrap();
        assert_eq!(t.lines(), ["|  b  | a   |     |", "| :-: | :-- | --- |", "|  4  | 3   |     |", "|  2  | 1   |     |", "|     |     |     |"]);
        t.apply(Op::DeleteColumn(2), (0, 2)).unwrap();
        t.apply(Op::DeleteColumn(1), (0, 0)).unwrap();
        assert!(t.apply(Op::DeleteColumn(0), (0, 0)).is_none(), "the last column stays");
        let e = t.apply(Op::DeleteRow(3), (3, 0)).unwrap();
        assert_eq!((e.lines.len(), e.caret.0), (4, 3));
    }

    #[test]
    fn copied_cells() {
        let rows = |s: &str| copied_rows(s).map(|r| r.into_iter().map(|r| r.join("/")).collect::<Vec<_>>());
        assert_eq!(rows("a\tb\r\n1\t2\r\n"), Some(vec!["a/b".into(), "1/2".into()]));
        assert_eq!(rows("name,city\nIda,\"Oslo, NO\"\n"), Some(vec!["name/city".into(), "Ida/Oslo, NO".into()]));
        assert_eq!(rows("a\t\"two\nlines\""), Some(vec!["a/two\nlines".into()]));
        assert_eq!(rows("Hello, world\nBye, moon\n"), None, "prose");
        assert_eq!(rows("a,b\n"), None, "one line with a comma");
        assert_eq!(rows("\tindented\n\tcode\n"), None);
        assert_eq!(rows("| a | b |\n|---|---|\n"), None);
        assert_eq!(rows("word"), None);
        assert_eq!(rows(""), None);
        let t = Table::from_rows(&copied_rows("a\tb|c\n1\t\"x\ny\"").unwrap(), "").unwrap();
        assert_eq!(t.lines(), [r"| a   | b\|c   |", "| --- | ------ |", "| 1   | x<br>y |"]);
        assert_eq!(cell_text(r"a\|b\"), r"a\|b\\");
    }

    #[test]
    fn copied_cells_go_over_a_table() {
        let mut t = table("| a | b |\n|---|---|\n| 1 | 2 |");
        let e = t.paste(1, 1, &[vec!["x".into(), "y".into()], vec!["z".into(), "w".into()]]);
        assert_eq!(e.lines, ["| a   | b   |     |", "| --- | --- | --- |", "| 1   | x   | y   |", "|     | z   | w   |"]);
        assert_eq!(&e.lines[3][e.caret.1], "w");
    }

    #[test]
    fn the_cell_at_a_place() {
        let s = "| a | bc |";
        assert_eq!([0, 1, 3, 4, 5, 6, 9, 10].map(|at| cell_at(0, s, at).1), [0, 0, 0, 0, 1, 1, 1, 1]);
        assert_eq!(cell_at(1, "|---|---|", 5), (0, 1));
        assert_eq!(cell_at(2, s, 0), (1, 0));
    }
}
