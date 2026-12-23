//! What differs between two texts, by path and not by line: order of keys, spaces and the way
//! a number of the same digits is written around do not matter.

use crate::path::{self, Step};
use crate::{Job, Kind, Node, Tree, PAGE};
use std::collections::{HashMap, HashSet};

/// Differences listed; the others are counted.
pub const MAX: usize = 10_000;
/// Containers with more children are compared by position only.
const KEYED: usize = 200_000;
/// Values up to this size are looked at as bytes first.
const COPIES: usize = 4 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Removed,
    Changed,
}

#[derive(Clone, Debug)]
pub struct Difference {
    pub path: Vec<Step>,
    pub change: Change,
    /// In the first text; none for something added.
    pub left: Option<Node>,
    pub right: Option<Node>,
}

#[derive(Debug, Default)]
pub struct Differences {
    pub list: Vec<Difference>,
    pub count: usize,
}

fn children(t: &Tree, n: &Node) -> Vec<Node> {
    (0..n.count.div_ceil(PAGE)).flat_map(|p| t.page(n, p)).filter(|c| !matches!(c.kind, Kind::Comment | Kind::Instruction)).collect()
}

/// The key of an item of a list, when it says which one it is.
fn identity(t: &Tree, items: &[Node]) -> Option<Vec<String>> {
    ["id", "key", "name", "uuid", "code"].into_iter().find_map(|field| {
        let mut seen = HashSet::new();
        let of = |n: &Node| -> Option<String> {
            let c = t.page(n, 0).into_iter().find(|c| c.key.is_some() && !c.kind.is_container() && t.key(c).as_deref() == Some(field))?;
            Some(format!("{field}={}", t.value(&c, 512).0))
        };
        let ids: Option<Vec<String>> = items.iter().map(|n| of(n).filter(|id| seen.insert(id.clone()))).collect();
        ids.filter(|v| !v.is_empty())
    })
}

/// What pairs the children of two containers: their keys, what identifies them, or their order.
fn names(a: (&Tree, &[Node]), b: (&Tree, &[Node])) -> (Vec<String>, Vec<String>) {
    let keyed = a.1.iter().chain(b.1).any(|n| n.key.is_some());
    let numbered = |(t, items): (&Tree, &[Node])| -> Vec<String> {
        let mut seen: HashMap<String, usize> = HashMap::new();
        let name = |n: &Node| match n.kind {
            Kind::Attribute => format!("@{}", t.key(n).unwrap_or_default()),
            _ => t.key(n).unwrap_or_default(),
        };
        // Repeated names are paired in their order.
        items
            .iter()
            .map(|n| {
                let k = name(n);
                let i = seen.entry(k.clone()).or_insert(0);
                *i += 1;
                format!("{k}\u{0}{i}")
            })
            .collect()
    };
    if keyed {
        return (numbered(a), numbered(b));
    }
    if a.1.len().max(b.1.len()) <= KEYED {
        if let (Some(x), Some(y)) = (identity(a.0, a.1), identity(b.0, b.1)) {
            return (x, y);
        }
    }
    let order = |n: usize| (0..n).map(|i| i.to_string()).collect();
    (order(a.1.len()), order(b.1.len()))
}

fn same(a: (&Tree, &Node), b: (&Tree, &Node)) -> bool {
    let text = |k: Kind| matches!(k, Kind::Text | Kind::CData);
    if a.1.kind != b.1.kind && !(text(a.1.kind) && text(b.1.kind)) {
        return false;
    }
    let raw = |(t, n): (&Tree, &Node)| t.src.bytes(n.start..n.end);
    let (x, y) = (raw(a), raw(b));
    x == y || a.0.value_text(a.1.kind, &String::from_utf8_lossy(&x)) == b.0.value_text(b.1.kind, &String::from_utf8_lossy(&y))
}

/// For a background thread. `None`: cancelled.
pub fn compare(a: &Tree, b: &Tree, job: &Job) -> Option<Differences> {
    let mut out = Differences::default();
    let mut left = vec![(a.top(), b.top(), Vec::<Step>::new())];
    let mut add = |d: Difference| {
        if out.list.len() < MAX {
            out.list.push(d);
        }
        out.count += 1;
    };
    while let Some((x, y, path)) = left.pop() {
        if job.cancelled() {
            return None;
        }
        job.set_done(x.start);
        // Two copies of the same bytes have no differences in them.
        let (from, to) = (x.extent(), y.extent());
        if from.len() == to.len() && from.len() <= COPIES && a.src.bytes(from) == b.src.bytes(to) {
            continue;
        }
        let renamed = path.is_empty() && x.kind == Kind::Element && a.key(&x) != b.key(&y);
        if x.kind != y.kind || !x.kind.is_container() || renamed {
            if renamed || !same((a, &x), (b, &y)) {
                add(Difference { path, change: Change::Changed, left: Some(x), right: Some(y) });
            }
            continue;
        }
        let (xs, ys) = (children(a, &x), children(b, &y));
        let (xn, yn) = names((a, &xs), (b, &ys));
        let there: HashMap<&String, &Node> = yn.iter().zip(&ys).collect();
        let had: HashSet<&String> = xn.iter().collect();
        let to = |t: &Tree, n: &Node| -> Vec<Step> {
            let s = match n.kind {
                Kind::Element => Step::Element(t.key(n).unwrap_or_default(), Some(n.index + 1)),
                _ => path::step(t, n),
            };
            path.iter().cloned().chain([s]).collect()
        };
        let mut deeper = Vec::new();
        for (name, n) in xn.iter().zip(&xs) {
            match there.get(name) {
                None => add(Difference { path: to(a, n), change: Change::Removed, left: Some(n.clone()), right: None }),
                Some(m) if n.kind.is_container() && m.kind == n.kind => deeper.push((n.clone(), (*m).clone(), to(a, n))),
                Some(m) => {
                    if !same((a, n), (b, m)) {
                        add(Difference { path: to(a, n), change: Change::Changed, left: Some(n.clone()), right: Some((*m).clone()) });
                    }
                }
            }
        }
        for (_, m) in yn.iter().zip(&ys).filter(|(name, _)| !had.contains(name)) {
            add(Difference { path: to(b, m), change: Change::Added, left: None, right: Some(m.clone()) });
        }
        left.extend(deeper.into_iter().rev());
    }
    Some(out)
}
