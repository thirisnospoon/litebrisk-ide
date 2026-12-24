//! Which rows an outline of the tree has with some containers open: counted from what is open,
//! never listed, so a list of ten million items opens at once.

use crate::path::Step;
use crate::{Node, Tree, PAGE};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Arc;

/// Pages of children kept.
const KEPT: usize = 512;
/// Expand All opens so many containers at most.
pub const OPEN_AT_ONCE: usize = 5_000;

struct Open {
    node: Node,
    parent: usize,
    /// Children that were opened: their places here by their indices.
    kids: BTreeMap<usize, usize>,
    shown: bool,
    /// Rows below it now: 0 when it is folded.
    rows: usize,
}

/// A row: which open container it is in, and which child of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    container: usize,
    pub index: usize,
    pub depth: usize,
}

pub struct Rows {
    open: Vec<Open>,
    pages: HashMap<(usize, usize), Kept>,
    clock: u64,
}

/// When a page was last used, and its nodes.
type Kept = (u64, Arc<[Node]>);

impl Rows {
    /// The children of `top` are the first rows; a `top` without any is a row itself.
    pub fn new(top: Node) -> Rows {
        let rows = if top.opens() { top.count } else { 1 };
        Rows { open: vec![Open { node: top, parent: 0, kids: BTreeMap::new(), shown: true, rows }], pages: HashMap::new(), clock: 0 }
    }

    pub fn top(&self) -> &Node {
        &self.open[0].node
    }

    pub fn len(&self) -> usize {
        self.open[0].rows
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The rows of a range.
    pub fn places(&self, range: Range<usize>) -> Vec<Place> {
        let mut out = Vec::with_capacity(range.len());
        let end = range.end.min(self.len());
        // (container, next child, depth) of those around the place, the innermost last.
        let mut around = vec![(0usize, 0usize, 0usize)];
        let mut skip = range.start;
        while out.len() < end.saturating_sub(range.start) {
            let Some((c, from, depth)) = around.pop() else { break };
            let o = &self.open[c];
            let count = if c == 0 && !o.node.opens() { 1 } else { o.node.count };
            let mut next = from;
            let mut inside = None;
            // From one opened child to the next.
            for (&i, &k) in o.kids.range(from..) {
                let rows = self.open[k].rows;
                if rows == 0 {
                    continue;
                }
                let plain = i + 1 - next;
                if skip < plain {
                    let take = (plain - skip).min(end - range.start - out.len());
                    out.extend((next + skip..next + skip + take).map(|index| Place { container: c, index, depth }));
                    skip = 0;
                } else {
                    skip -= plain;
                }
                next = i + 1;
                if out.len() == end - range.start {
                    return out;
                }
                if skip < rows {
                    inside = Some(k);
                    break;
                }
                skip -= rows;
            }
            if let Some(k) = inside {
                around.push((c, next, depth));
                around.push((k, 0, depth + 1));
                continue;
            }
            let plain = count.saturating_sub(next);
            if skip < plain {
                let take = (plain - skip).min(end - range.start - out.len());
                out.extend((next + skip..next + skip + take).map(|index| Place { container: c, index, depth }));
                skip = 0;
            } else {
                skip -= plain;
            }
        }
        out
    }

    pub fn place(&self, row: usize) -> Option<Place> {
        self.places(row..row + 1).pop()
    }

    pub fn node(&mut self, tree: &Tree, p: Place) -> Option<Node> {
        let o = &self.open[p.container];
        if p.container == 0 && !o.node.opens() {
            return Some(o.node.clone());
        }
        self.clock += 1;
        let key = (p.container, p.index / PAGE);
        if let Some(page) = self.pages.get_mut(&key) {
            page.0 = self.clock;
            return page.1.get(p.index % PAGE).cloned();
        }
        if self.pages.len() >= KEPT {
            // The older half goes.
            let mut ages: Vec<u64> = self.pages.values().map(|p| p.0).collect();
            ages.sort_unstable();
            let middle = ages[ages.len() / 2];
            self.pages.retain(|_, p| p.0 > middle);
        }
        let page: Arc<[Node]> = tree.page(&o.node, key.1).into();
        let node = page.get(p.index % PAGE).cloned();
        self.pages.insert(key, (self.clock, page));
        node
    }

    /// The nodes down to this row, as [`Tree::locate`] gives them.
    pub fn chain(&mut self, tree: &Tree, p: Place) -> Vec<Node> {
        let mut chain: Vec<Node> = self.node(tree, p).into_iter().collect();
        let mut c = p.container;
        while c != 0 {
            chain.push(self.open[c].node.clone());
            c = self.open[c].parent;
        }
        // A value alone in its text holds the first rows; without children it is the row.
        if self.top().kind != crate::Kind::Root && self.top().opens() {
            chain.push(self.top().clone());
        }
        chain.reverse();
        chain
    }

    /// The row of the container a row is in; none at the first level.
    pub fn parent_row(&self, p: Place) -> Option<usize> {
        (p.container != 0).then(|| self.row_of(self.open[p.container].parent, self.open[p.container].node.index))
    }

    fn row_of(&self, container: usize, index: usize) -> usize {
        let above = |c: usize, i: usize| i + self.open[c].kids.range(..i).map(|(_, k)| self.open[*k].rows).sum::<usize>();
        let mut row = above(container, index);
        let mut c = container;
        while c != 0 {
            let o = &self.open[c];
            row += 1 + above(o.parent, o.node.index);
            c = o.parent;
        }
        row
    }

    pub fn is_open(&self, p: Place) -> bool {
        self.open[p.container].kids.get(&p.index).is_some_and(|k| self.open[*k].shown)
    }

    /// Opens or folds the container of a row.
    pub fn set_open(&mut self, tree: &Tree, p: Place, open: bool) {
        if let Some(node) = self.node(tree, p).filter(Node::opens) {
            self.set(p.container, node, open);
        }
    }

    fn set(&mut self, container: usize, node: Node, open: bool) -> usize {
        let index = node.index;
        let k = match self.open[container].kids.get(&index) {
            Some(k) => *k,
            None => {
                self.open.push(Open { node, parent: container, kids: BTreeMap::new(), shown: false, rows: 0 });
                let k = self.open.len() - 1;
                self.open[container].kids.insert(index, k);
                k
            }
        };
        if self.open[k].shown != open {
            self.open[k].shown = open;
            let rows = match open {
                true => self.open[k].node.count + self.open[k].kids.values().map(|k| self.open[*k].rows).sum::<usize>(),
                false => 0,
            };
            let old = std::mem::replace(&mut self.open[k].rows, rows);
            let mut c = k;
            while c != 0 {
                c = self.open[c].parent;
                if !self.open[c].shown {
                    break;
                }
                self.open[c].rows = self.open[c].rows + rows - old;
            }
        }
        k
    }

    /// Opens what is around the last node of a chain from [`Tree::locate`]; its row.
    pub fn reveal(&mut self, chain: &[Node]) -> Option<usize> {
        // The chain begins at the text's first level, which may be the top itself.
        let from = match chain.iter().position(|n| n.is(self.top())) {
            Some(i) => i + 1,
            None if self.top().kind == crate::Kind::Root => 0,
            None => return None,
        };
        let (last, around) = chain[from..].split_last()?;
        let mut c = 0;
        for n in around {
            c = self.set(c, n.clone(), true);
        }
        Some(self.row_of(c, last.index))
    }

    /// The row of the last node of a chain, or of the folded container that hides it.
    pub fn nearest(&self, chain: &[Node]) -> Option<usize> {
        let from = match chain.iter().position(|n| n.is(self.top())) {
            Some(i) => i + 1,
            None if self.top().kind == crate::Kind::Root => 0,
            None => return None,
        };
        let mut c = 0;
        for (i, n) in chain.iter().enumerate().skip(from) {
            match self.open[c].kids.get(&n.index).filter(|k| self.open[**k].shown) {
                Some(k) if i + 1 < chain.len() => c = *k,
                _ => return Some(self.row_of(c, n.index)),
            }
        }
        None
    }

    /// Opens the container of a row and what is in it, to `depth` levels. False: some stayed
    /// folded, there are too many.
    pub fn open_all(&mut self, tree: &Tree, p: Option<Place>, depth: usize) -> bool {
        let start = match p {
            None => 0,
            Some(p) => match self.node(tree, p).filter(Node::opens) {
                Some(n) => self.set(p.container, n, true),
                None => return true,
            },
        };
        let mut next = std::collections::VecDeque::from([(start, 1usize)]);
        let mut opened = 0;
        while let Some((c, level)) = next.pop_front() {
            if level >= depth {
                continue;
            }
            let node = self.open[c].node.clone();
            for page in 0..node.count.div_ceil(PAGE) {
                for n in tree.page(&node, page).into_iter().filter(Node::opens) {
                    if opened == OPEN_AT_ONCE {
                        return false;
                    }
                    opened += 1;
                    let k = self.set(c, n, true);
                    next.push_back((k, level + 1));
                }
                // Long lists of plain values are not gone through to the end.
                if page * PAGE > OPEN_AT_ONCE * 4 {
                    return false;
                }
            }
        }
        true
    }

    pub fn fold_all(&mut self) {
        let top = self.open[0].node.clone();
        *self = Rows::new(top);
    }

    /// The paths of what is open, for the tree of a changed text.
    pub fn opened(&self, tree: &Tree) -> Vec<Vec<Step>> {
        let mut out = Vec::new();
        for (i, o) in self.open.iter().enumerate().skip(1).filter(|(_, o)| o.shown).take(OPEN_AT_ONCE) {
            let mut steps = vec![crate::path::step(tree, &o.node)];
            let mut c = self.open[i].parent;
            while c != 0 {
                steps.push(crate::path::step(tree, &self.open[c].node));
                c = self.open[c].parent;
            }
            steps.reverse();
            out.push(steps);
        }
        out
    }

    /// Opens those of `paths` that are still there. Containers come after those around them.
    pub fn reopen(&mut self, tree: &Tree, paths: &[Vec<Step>]) {
        let mut known: HashMap<&[Step], usize> = HashMap::from([(&[][..], 0)]);
        let mut paths: Vec<&Vec<Step>> = paths.iter().collect();
        paths.sort_by_key(|p| p.len());
        for path in paths {
            let Some((last, around)) = path.split_last() else { continue };
            let Some(&c) = known.get(around) else { continue };
            let inside = self.open[c].node.clone();
            if let Some(n) = crate::path::child(tree, &inside, last).filter(Node::opens) {
                known.insert(path, self.set(c, n, true));
            }
        }
    }
}
