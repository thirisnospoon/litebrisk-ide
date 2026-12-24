//! Two tables side by side: their rows by a key, or one after another, what changed in each, and
//! the columns only one of them has.

use crate::{number, Table};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// A table and whether its first row has the names of the columns.
#[derive(Clone, Copy)]
pub struct Side<'a> {
    pub table: &'a Table,
    pub header: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// Its place in each table.
    pub a: Option<usize>,
    pub b: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Same,
    Changed,
    /// Only the second table has it.
    Added,
    /// Only the first one has it.
    Removed,
}

/// A row of either table or of both, by its number in each, the header left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pair {
    pub a: Option<u32>,
    pub b: Option<u32>,
    /// Places among the columns.
    pub changed: Vec<u16>,
}

impl Pair {
    pub fn status(&self) -> Status {
        match (self.a, self.b) {
            (Some(_), Some(_)) if self.changed.is_empty() => Status::Same,
            (Some(_), Some(_)) => Status::Changed,
            (Some(_), None) => Status::Removed,
            _ => Status::Added,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub same: usize,
    pub changed: usize,
    pub added: usize,
    pub removed: usize,
    /// Rows whose key an earlier row of the same table has: paired in their order.
    pub repeated: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Comparison {
    pub columns: Vec<Column>,
    /// In the order of the first table; what was added stands behind the row it follows.
    pub rows: Vec<Pair>,
    pub counts: Counts,
}

/// What a row of the text of [`Comparison::text`] is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub status: Status,
    /// Places among the columns of that text.
    pub changed: Vec<u16>,
}

/// Between the old and the new value in a cell.
pub const ARROW: &str = " → ";

fn names(s: Side) -> Vec<String> {
    let mut names: Vec<String> = if s.header { s.table.fields(0).map(|f| s.table.value(f).trim().to_string()).collect() } else { Vec::new() };
    names.resize(s.table.columns(), String::new());
    names
}

/// The columns of both by name; those of the first table first, then what the second one adds.
/// Without names they are paired by their places.
pub fn columns(a: Side, b: Side) -> Vec<Column> {
    if !a.header || !b.header {
        let named = names(if a.header { a } else { b });
        let has = |s: Side, i: usize| (i < s.table.columns()).then_some(i);
        return (0..a.table.columns().max(b.table.columns()))
            .map(|i| Column { name: named.get(i).cloned().unwrap_or_default(), a: has(a, i), b: has(b, i) })
            .collect();
    }
    let mut left: HashMap<String, std::collections::VecDeque<usize>> = HashMap::new();
    let second = names(b);
    for (i, n) in second.iter().enumerate() {
        left.entry(n.clone()).or_default().push_back(i);
    }
    let mut out: Vec<Column> = names(a)
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let b = left.get_mut(&name).and_then(|l| l.pop_front());
            Column { name, a: Some(i), b }
        })
        .collect();
    let mut rest: Vec<usize> = left.into_values().flatten().collect();
    rest.sort_unstable();
    out.extend(rest.into_iter().map(|i| Column { name: second[i].clone(), a: None, b: Some(i) }));
    out
}

/// The values of some columns of a row, by their places, in one text.
fn joined(s: Side, row: usize, places: &[usize]) -> String {
    let mut parts = vec![String::new(); places.len()];
    for (i, f) in s.table.fields(row + s.header as usize).enumerate() {
        for (part, _) in parts.iter_mut().zip(places).filter(|(_, p)| **p == i) {
            *part = s.table.value(f).into_owned();
        }
    }
    parts.join("\u{1f}")
}

fn count(s: Side) -> usize {
    s.table.len().saturating_sub(s.header as usize)
}

/// Whether every row has something in these columns, and no two the same.
fn unique(s: Side, places: &[usize], stop: &AtomicBool) -> bool {
    let mut seen = std::collections::HashSet::with_capacity(count(s));
    (0..count(s)).all(|r| {
        let key = joined(s, r, places);
        !stop.load(Ordering::Relaxed) && !key.split('\u{1f}').any(|p| p.trim().is_empty()) && seen.insert(key)
    })
}

/// The columns that tell the rows of both tables apart, by their places among `columns`: one that
/// is called an id, any other, or two of the first ones. Empty: there are none.
pub fn guess_key(a: Side, b: Side, columns: &[Column], stop: &AtomicBool) -> Vec<usize> {
    let both: Vec<(usize, usize, usize)> = columns.iter().enumerate().filter_map(|(i, c)| Some((i, c.a?, c.b?))).collect();
    let rank = |i: usize| {
        let n = columns[i].name.to_lowercase();
        match n.as_str() {
            "id" | "uuid" | "guid" | "key" | "pk" => 0,
            n if n.ends_with("_id") || n.ends_with("id)") || n.ends_with("_key") || n.ends_with("code") => 1,
            _ => 2,
        }
    };
    let mut one = both.clone();
    one.sort_by_key(|(i, ..)| rank(*i));
    let fits = |set: &[(usize, usize, usize)]| {
        let (x, y): (Vec<usize>, Vec<usize>) = set.iter().map(|s| (s.1, s.2)).unzip();
        unique(a, &x, stop) && unique(b, &y, stop)
    };
    if let Some(c) = one.iter().find(|c| fits(&[**c])) {
        return vec![c.0];
    }
    let first = &both[..both.len().min(4)];
    for (i, x) in first.iter().enumerate() {
        for y in &first[i + 1..] {
            if fits(&[*x, *y]) {
                return vec![x.0, y.0];
            }
        }
    }
    Vec::new()
}

/// Compares the rows. `key`: places among `columns`, of columns both have; empty: the first row
/// with the first, the second with the second. `by_value`: `1`, `1.0` and `1e0` are the same.
/// None: it was stopped.
pub fn compare(a: Side, b: Side, columns: Vec<Column>, key: &[usize], by_value: bool, stop: &AtomicBool) -> Option<Comparison> {
    let (na, nb) = (count(a), count(b));
    let places: Vec<(usize, usize)> = key.iter().filter_map(|&k| columns.get(k)).filter_map(|c| Some((c.a?, c.b?))).collect();
    let (key_a, key_b): (Vec<usize>, Vec<usize>) = places.into_iter().unzip();
    let mut counts = Counts::default();
    let mut partner: Vec<Option<u32>> = vec![None; na];
    if key_a.is_empty() {
        partner.iter_mut().take(nb).enumerate().for_each(|(i, p)| *p = Some(i as u32));
    } else {
        let mut there: HashMap<String, Vec<u32>> = HashMap::with_capacity(nb);
        for r in (0..nb).rev() {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            let rows = there.entry(joined(b, r, &key_b)).or_default();
            counts.repeated += !rows.is_empty() as usize;
            rows.push(r as u32);
        }
        let mut seen = std::collections::HashSet::with_capacity(na);
        for (r, p) in partner.iter_mut().enumerate() {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            let k = joined(a, r, &key_a);
            *p = there.get_mut(&k).and_then(Vec::pop);
            counts.repeated += !seen.insert(k) as usize;
        }
    }
    // Behind which row of the first table each new one stands.
    let mut row_of = vec![None; nb];
    for (r, p) in partner.iter().enumerate() {
        if let Some(p) = p {
            row_of[*p as usize] = Some(r);
        }
    }
    let mut added: HashMap<Option<usize>, Vec<u32>> = HashMap::new();
    let mut behind = None;
    for (r, before) in row_of.into_iter().enumerate() {
        match before {
            Some(x) => behind = Some(x),
            None => added.entry(behind).or_default().push(r as u32),
        }
    }
    let mut rows = Vec::with_capacity(na + nb);
    let mut extra = |at: Option<usize>, rows: &mut Vec<Pair>| {
        let new = added.remove(&at).unwrap_or_default();
        counts.added += new.len();
        rows.extend(new.into_iter().map(|b| Pair { a: None, b: Some(b), changed: Vec::new() }));
    };
    let mut counted = Counts::default();
    extra(None, &mut rows);
    for (r, p) in partner.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let changed = p.map(|p| changed(a, r, b, p as usize, &columns, by_value)).unwrap_or_default();
        match (p, changed.is_empty()) {
            (None, _) => counted.removed += 1,
            (_, true) => counted.same += 1,
            _ => counted.changed += 1,
        }
        rows.push(Pair { a: Some(r as u32), b: *p, changed });
        extra(Some(r), &mut rows);
    }
    let counts = Counts { added: counts.added, repeated: counts.repeated, ..counted };
    Some(Comparison { columns, rows, counts })
}

fn changed(a: Side, ra: usize, b: Side, rb: usize, columns: &[Column], by_value: bool) -> Vec<u16> {
    let fields = |s: Side, r: usize| s.table.fields(r + s.header as usize).collect::<Vec<_>>();
    let (fa, fb) = (fields(a, ra), fields(b, rb));
    let mut out = Vec::new();
    for (i, c) in columns.iter().enumerate() {
        let (Some(x), Some(y)) = (c.a, c.b) else { continue };
        let x = fa.get(x).map(|f| a.table.value(*f)).unwrap_or_default();
        let y = fb.get(y).map(|f| b.table.value(*f)).unwrap_or_default();
        let same = x == y || (by_value && number(&x).zip(number(&y)).is_some_and(|(x, y)| x == y));
        if !same {
            out.push(i as u16);
        }
    }
    out
}

fn put(out: &mut String, v: &str) {
    if v.contains(['\t', '\n', '\r', '"']) {
        out.push('"');
        out.push_str(&v.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(v);
    }
}

impl Comparison {
    /// The comparison as a tab-separated table: a column with the sign of the row (`=`, `~`, `+`,
    /// `-`), then all columns; a changed cell has the old value and the new one. `all`: the rows
    /// that are the same too. At most `max` rows. The marks are those of its rows, and the last
    /// value tells whether there are more.
    pub fn text(&self, a: Side, b: Side, all: bool, max: usize) -> (String, Vec<Mark>, bool) {
        let mut out = String::from("±");
        for (i, c) in self.columns.iter().enumerate() {
            out.push('\t');
            // A column without a name still has to be a field of the header.
            put(&mut out, &if c.name.is_empty() { (i + 1).to_string() } else { c.name.clone() });
        }
        let mut marks = Vec::new();
        for p in &self.rows {
            let status = p.status();
            if status == Status::Same && !all {
                continue;
            }
            if marks.len() == max {
                return (out, marks, true);
            }
            out.push('\n');
            out.push(match status {
                Status::Same => '=',
                Status::Changed => '~',
                Status::Added => '+',
                Status::Removed => '-',
            });
            let fields = |s: Side, r: Option<u32>| r.map(|r| s.table.fields(r as usize + s.header as usize).collect::<Vec<_>>()).unwrap_or_default();
            let (fa, fb) = (fields(a, p.a), fields(b, p.b));
            for (i, c) in self.columns.iter().enumerate() {
                out.push('\t');
                let x = c.a.and_then(|x| fa.get(x)).map(|f| a.table.value(*f));
                let y = c.b.and_then(|y| fb.get(y)).map(|f| b.table.value(*f));
                match (x, y) {
                    (x, y) if p.changed.binary_search(&(i as u16)).is_ok() => put(&mut out, &format!("{}{ARROW}{}", x.unwrap_or_default(), y.unwrap_or_default())),
                    // The same by value: as the new one writes it.
                    (_, Some(v)) | (Some(v), None) => put(&mut out, &v),
                    (None, None) => {}
                }
            }
            marks.push(Mark { status, changed: p.changed.iter().map(|c| c + 1).collect() });
        }
        (out, marks, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> Table {
        Table::parse(text.into(), b',').unwrap()
    }

    fn run(a: &str, b: &str, by_value: bool) -> (Vec<usize>, Comparison, String) {
        let (a, b) = (table(a), table(b));
        let (a, b) = (Side { table: &a, header: true }, Side { table: &b, header: true });
        let go = AtomicBool::new(false);
        let cols = columns(a, b);
        let key = guess_key(a, b, &cols, &go);
        let c = compare(a, b, cols, &key, by_value, &go).unwrap();
        let (text, marks, more) = c.text(a, b, false, 100);
        assert_eq!((text.lines().count() >= marks.len(), more), (true, false));
        (key, c, text)
    }

    #[test]
    fn rows_by_their_key() {
        let a = "name,id,price\napple,1,10\npear,2,20\nplum,3,30\nfig,4,40\n";
        let b = "id,name,price,stock\n1,apple,10.0,5\n9,\"new, one\",1,1\n3,plum,31,5\n4,\"f\tg\",40,\n";
        let (key, c, text) = run(a, b, false);
        assert_eq!(key, [1]);
        assert_eq!(c.columns.iter().map(|c| (c.name.as_str(), c.a, c.b)).collect::<Vec<_>>(), [("name", Some(0), Some(1)), ("id", Some(1), Some(0)), ("price", Some(2), Some(2)), ("stock", None, Some(3))]);
        assert_eq!(c.counts, Counts { same: 0, changed: 3, added: 1, removed: 1, repeated: 0 });
        assert_eq!(text, "±\tname\tid\tprice\tstock\n~\tapple\t1\t10 → 10.0\t5\n+\tnew, one\t9\t1\t1\n-\tpear\t2\t20\t\n~\tplum\t3\t30 → 31\t5\n~\t\"fig → f\tg\"\t4\t40\t");
        let (_, c, _) = run(a, b, true);
        assert_eq!((c.counts.same, c.counts.changed), (1, 2));
    }

    #[test]
    fn without_a_key_by_order() {
        let (key, c, _) = run("a,b\n1,1\n1,1\n2,2\n", "a,b\n1,1\n1,3\n", false);
        assert!(key.is_empty());
        assert_eq!(c.counts, Counts { same: 1, changed: 1, added: 0, removed: 1, repeated: 0 });
        // Two columns together.
        let (key, c, _) = run("day,shop,sum\n1,a,5\n1,b,5\n2,a,5\n", "day,shop,sum\n2,a,6\n1,a,5\n1,b,5\n", false);
        assert_eq!((key, c.counts.same, c.counts.changed), (vec![0, 1], 2, 1));
    }

    #[test]
    fn repeated_keys_go_in_pairs() {
        let (a, b) = (table("id,v\n1,a\n1,b\n2,c\n"), table("id,v\n1,a\n1,x\n1,y\n"));
        let (a, b) = (Side { table: &a, header: true }, Side { table: &b, header: true });
        let c = compare(a, b, columns(a, b), &[0], false, &AtomicBool::new(false)).unwrap();
        assert_eq!(c.counts, Counts { same: 1, changed: 1, added: 1, removed: 1, repeated: 3 });
        assert_eq!(c.text(a, b, true, 2).2, true);
        assert_eq!(compare(a, b, columns(a, b), &[0], false, &AtomicBool::new(true)), None);
    }

    #[test]
    fn odd_tables() {
        let (_, c, _) = run("", "a\n1\n", false);
        assert_eq!((c.counts.added, c.columns.len()), (1, 1));
        let (_, c, text) = run("a,b,c\n1\n", "a,b\n1,\n", false);
        assert_eq!((c.counts.same, text.as_str()), (1, "±\ta\tb\tc"));
        // Without headers, by the places of the columns.
        let (a, b) = (table("1,x\n2,y\n"), table("1,x\n2,z\n"));
        let (a, b) = (Side { table: &a, header: false }, Side { table: &b, header: false });
        let c = compare(a, b, columns(a, b), &[0], false, &AtomicBool::new(false)).unwrap();
        assert_eq!((c.counts.same, c.counts.changed), (1, 1));
        // The same name twice.
        let (_, c, _) = run("x,x\n1,2\n", "x,x\n1,3\n", false);
        assert_eq!(c.rows[0].changed, [1]);
    }
}
