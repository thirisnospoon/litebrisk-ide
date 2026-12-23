//! A list of objects as a table: a column for every key, a row for every item.

use crate::{Job, Kind, Node, Tree, PAGE};
use std::collections::HashMap;

/// Keys past so many get no column.
pub const MAX_COLUMNS: usize = 1000;
/// The text of a cell with a value in it, or a very long one.
const CELL: usize = 400;

/// What a table shows, as tab-separated text with the names in the first row.
#[derive(Debug, Default)]
pub struct Table {
    pub columns: Vec<String>,
    pub text: String,
    pub rows: usize,
    /// Keys that got no column.
    pub left_out: usize,
}

/// The name of the column with items that are no objects, and with the text of an element.
pub const VALUE: &str = "(value)";

/// Whether the children of a node are worth a table: most of the first ones are objects.
pub fn fits(tree: &Tree, n: &Node) -> bool {
    if !matches!(n.kind, Kind::Array | Kind::Root | Kind::Element) || n.count < 2 {
        return false;
    }
    let page = tree.page(n, 0);
    let kids: Vec<&Node> = page.iter().filter(|c| c.kind != Kind::Attribute).collect();
    let objects = kids.iter().filter(|c| c.kind == Kind::Object || (c.kind == Kind::Element && c.opens())).count();
    objects > 0 && objects * 2 >= kids.len() && same_names(tree, &kids)
}

/// Elements are a list when they have one name.
fn same_names(tree: &Tree, kids: &[&Node]) -> bool {
    let mut names = kids.iter().filter(|c| c.kind == Kind::Element).map(|c| tree.key(c));
    match names.next() {
        Some(first) => names.all(|n| n == first),
        None => true,
    }
}

fn pages<'a>(tree: &'a Tree, n: &'a Node) -> impl Iterator<Item = Node> + 'a {
    (0..n.count.div_ceil(PAGE)).flat_map(|p| tree.page(n, p))
}

/// The column of a child of an item.
fn column(tree: &Tree, c: &Node) -> String {
    match c.kind {
        Kind::Attribute => format!("@{}", tree.key(c).unwrap_or_default()),
        _ => tree.key(c).unwrap_or_else(|| VALUE.into()),
    }
}

/// The cells of an item: what each child is called, and it.
fn cells(tree: &Tree, item: &Node) -> Vec<(String, Node)> {
    if !matches!(item.kind, Kind::Object | Kind::Element) {
        return vec![(VALUE.into(), item.clone())];
    }
    pages(tree, item).take(MAX_COLUMNS * 2).map(|c| (column(tree, &c), c)).collect()
}

/// Items that become rows: attributes of the list itself are none.
fn is_row(n: &Node) -> bool {
    n.kind != Kind::Attribute && n.kind != Kind::Comment
}

/// For a background thread. `None`: cancelled.
pub fn build(tree: &Tree, list: &Node, job: &Job) -> Option<Table> {
    let mut t = Table::default();
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut left_out = std::collections::HashSet::new();
    for (i, item) in pages(tree, list).filter(is_row).enumerate() {
        if i.is_multiple_of(256) {
            if job.cancelled() {
                return None;
            }
            job.set_done((item.start - list.start) / 2);
        }
        for (name, _) in cells(tree, &item) {
            if places.contains_key(&name) || left_out.contains(&name) {
                continue;
            }
            if t.columns.len() < MAX_COLUMNS {
                places.insert(name.clone(), t.columns.len());
                t.columns.push(name);
            } else {
                left_out.insert(name);
            }
        }
    }
    t.left_out = left_out.len();
    let names: Vec<String> = t.columns.iter().map(|c| field(c)).collect();
    t.text = names.join("\t");
    let mut row = vec![String::new(); t.columns.len()];
    for (i, item) in pages(tree, list).filter(is_row).enumerate() {
        if i.is_multiple_of(256) {
            if job.cancelled() {
                return None;
            }
            job.set_done((item.start - list.start) / 2 + (list.end - list.start) / 2);
        }
        for (name, c) in cells(tree, &item) {
            if let Some(&at) = places.get(&name) {
                row[at] = field(&cell(tree, &c));
            }
        }
        t.text.push('\n');
        for (i, c) in row.iter_mut().enumerate() {
            if i > 0 {
                t.text.push('\t');
            }
            t.text.push_str(c);
            c.clear();
        }
        t.rows += 1;
    }
    Some(t)
}

fn cell(tree: &Tree, c: &Node) -> String {
    if c.kind.is_container() && c.text.is_none() {
        return preview(tree, c, CELL);
    }
    let (mut v, cut) = tree.value(c, CELL * 16);
    if cut {
        v.push('…');
    }
    v
}

/// A field of tab-separated text.
fn field(s: &str) -> String {
    if s.contains(['\t', '\n', '\r']) || s.starts_with('"') {
        return format!("\"{}\"", s.replace('"', "\"\""));
    }
    s.to_string()
}

/// The child of the list in row `row`, and the part of it in the column of this name.
pub fn at(tree: &Tree, list: &Node, row: usize, column: &str) -> Option<(Node, Option<Node>)> {
    let first = pages(tree, list).take_while(|c| c.kind == Kind::Attribute).count();
    let mut index = first + row;
    let mut item = tree.page(list, index / PAGE).into_iter().nth(index % PAGE)?;
    // Comments between the elements are no rows.
    if tree.format == crate::Format::Xml {
        let (i, n) = pages(tree, list).enumerate().filter(|(_, n)| is_row(n)).nth(row)?;
        (index, item) = (i, n);
    }
    debug_assert_eq!(item.index, index);
    let cell = cells(tree, &item).into_iter().filter(|(name, _)| name == column).last().map(|c| c.1);
    Some((item, cell))
}

/// What is in a container, on one line: `id: 1, name: "Zoë", tags: [3]`.
pub fn preview(tree: &Tree, n: &Node, max: usize) -> String {
    let mut out = String::new();
    // More children than fit are not looked at.
    for (i, c) in tree.page(n, 0).into_iter().enumerate() {
        if out.len() >= max || i >= 24 {
            break;
        }
        if i > 0 {
            out.push_str(if n.kind == Kind::Element { "  " } else { ", " });
        }
        match c.kind {
            Kind::Attribute => out.push_str(&format!("{}=", tree.key(&c).unwrap_or_default())),
            Kind::Element => out.push_str(&format!("{}: ", tree.key(&c).unwrap_or_default())),
            _ => {
                if let Some(k) = tree.key(&c) {
                    out.push_str(&k);
                    out.push_str(": ");
                }
            }
        }
        match c.kind {
            Kind::Object => out.push_str(&format!("{{{}}}", c.count)),
            Kind::Array => out.push_str(&format!("[{}]", c.count)),
            Kind::Element if c.text.is_none() => out.push_str(&format!("<{}>", c.count)),
            // As written: quotes tell a text from a number.
            Kind::String | Kind::Attribute => {
                let (raw, cut) = tree.raw(c.start..c.end, 60);
                out.push_str(&raw);
                if cut {
                    out.push('…');
                }
            }
            _ => {
                let (v, cut) = tree.value(&c, 60);
                out.push_str(&v);
                if cut {
                    out.push('…');
                }
            }
        }
    }
    let mut out: String = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.len() > max {
        out.truncate(out.floor_char_boundary(max));
        out.push('…');
    }
    out
}
