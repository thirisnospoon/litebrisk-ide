//! Sorting and filtering the rows of a [`Table`]: the result is an order of row numbers.

use crate::{number, Field, Table};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    pub ascending: bool,
}

/// Which rows to show, and in which order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Arrange {
    /// The first row is a header: it is not among the rows.
    pub header: bool,
    /// Only rows with this text in a field, in any case.
    pub filter: String,
    pub sort: Option<Sort>,
}

enum Key {
    Number(f64),
    Text(Field),
    /// An empty or missing field: always last.
    Empty,
}

impl Table {
    /// The rows that `a` shows, in its order (a scan of the text: run it off the UI thread).
    /// None when they are all the rows as they stand in the file.
    pub fn arrange(&self, a: &Arrange) -> Option<Vec<u32>> {
        let first = u32::from(a.header);
        let all = first..self.len() as u32;
        if a.filter.is_empty() && a.sort.is_none() {
            return None;
        }
        let mut rows: Vec<u32> = if a.filter.is_empty() {
            all.collect()
        } else {
            let needle = Needle::new(&a.filter);
            all.filter(|&r| self.fields(r as usize).any(|f| needle.is_in(&self.value(f)))).collect()
        };
        if let Some(sort) = a.sort {
            let mut keyed: Vec<(Key, u32)> = rows.iter().map(|&r| (self.key(r as usize, sort.column), r)).collect();
            keyed.sort_by(|(x, _), (y, _)| self.compare(x, y, sort.ascending));
            rows = keyed.into_iter().map(|(_, r)| r).collect();
        }
        Some(rows)
    }

    fn key(&self, row: usize, column: usize) -> Key {
        match self.fields(row).nth(column) {
            Some(f) if !self.raw(f).trim().is_empty() => match number(self.raw(f)) {
                Some(n) => Key::Number(n),
                None => Key::Text(f),
            },
            _ => Key::Empty,
        }
    }

    /// Numbers before text, both in the order asked for; empty fields after everything.
    fn compare(&self, a: &Key, b: &Key, ascending: bool) -> Ordering {
        let order = match (a, b) {
            (Key::Empty, Key::Empty) => return Ordering::Equal,
            (Key::Empty, _) => return Ordering::Greater,
            (_, Key::Empty) => return Ordering::Less,
            (Key::Number(x), Key::Number(y)) => x.total_cmp(y),
            (Key::Number(_), Key::Text(_)) => Ordering::Less,
            (Key::Text(_), Key::Number(_)) => Ordering::Greater,
            (Key::Text(x), Key::Text(y)) => {
                let (x, y) = (self.raw(*x), self.raw(*y));
                if x.is_ascii() && y.is_ascii() {
                    x.bytes().map(|c| c.to_ascii_lowercase()).cmp(y.bytes().map(|c| c.to_ascii_lowercase()))
                } else {
                    x.chars().flat_map(char::to_lowercase).cmp(y.chars().flat_map(char::to_lowercase))
                }
                .then_with(|| x.cmp(y))
            }
        };
        if ascending {
            order
        } else {
            order.reverse()
        }
    }
}

/// Text to look for in any case.
struct Needle {
    lower: String,
    ascii: bool,
}

impl Needle {
    fn new(s: &str) -> Self {
        Needle { lower: s.to_lowercase(), ascii: s.is_ascii() }
    }

    fn is_in(&self, s: &str) -> bool {
        if !self.ascii {
            return s.to_lowercase().contains(&self.lower);
        }
        // Without an allocation per field: a big file has millions.
        let (n, h) = (self.lower.as_bytes(), s.as_bytes());
        h.len() >= n.len() && h.windows(n.len()).any(|w| w[0].eq_ignore_ascii_case(&n[0]) && w.eq_ignore_ascii_case(n))
    }
}
