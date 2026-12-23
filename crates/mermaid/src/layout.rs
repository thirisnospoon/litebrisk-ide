//! Places a [`Graph`] in ranks (the layered drawing of Sugiyama and others): edges that close
//! a cycle are turned around, every node gets a rank, edges over several ranks get an item in
//! each of them, the items of a rank are ordered to cross few edges, then placed so that
//! the edges are short. Everything here is in "along" (the direction of the edges) and "across"
//! coordinates; the caller turns them into x and y.
//!
//! Groups are kept together in every rank: items are ordered by their group first, and a
//! group's place among its siblings is the same in all ranks, so the boxes never overlap and
//! nothing foreign lies in them.

use crate::graph::{End, Graph};
use crate::Error;
use std::cmp::Ordering;

/// Space between ranks, and between neighbours in one.
const RANK_GAP: f32 = 40.;
const GAP: f32 = 28.;
/// Edges that pass each other need less.
const EDGE_GAP: f32 = 12.;
/// Between a group's border and what it holds.
const PAD: f32 = 16.;
const MAX_ITEMS: usize = 12_000;
const MAX_LENGTH: usize = 10;
const ORDER_SWEEPS: usize = 10;
const PLACE_SWEEPS: usize = 300;

/// The size of a box: across the edges and along them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub across: f32,
    pub along: f32,
}

/// What the caller measured.
pub struct Sizes {
    pub nodes: Vec<Size>,
    /// Extra room after a node across the edges (for its loops).
    pub after: Vec<f32>,
    /// Of the edges' labels; None for an edge without one.
    pub labels: Vec<Option<Size>>,
    /// Of the groups' titles, and whether titles stand at the start of the "along" axis (the
    /// edges go down or up) or of the "across" one.
    pub titles: Vec<Size>,
    pub title_along: bool,
    /// A rank that would be wider than this is laid out as several; infinite for never.
    pub wrap: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Span {
    pub from: f32,
    pub to: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub across: Span,
    pub along: Span,
}

/// An edge's way: straight pieces between consecutive points of the same `across`, curves
/// between the others.
#[derive(Clone, Debug, Default)]
pub struct Route {
    /// (across, along), from the edge's start to its end.
    pub points: Vec<(f32, f32)>,
    pub label: Option<(f32, f32)>,
}

#[derive(Debug, Default)]
pub struct Layout {
    /// The nodes' centers: (across, along).
    pub nodes: Vec<(f32, f32)>,
    pub groups: Vec<Area>,
    /// One per edge; empty for a loop.
    pub routes: Vec<Route>,
    pub across: f32,
    pub along: f32,
}

/// Something with a place in one rank: a node, a piece of a long edge, or the room of a group
/// in a rank where it has nothing.
struct Item {
    rank: usize,
    /// Extent before and after its center.
    before: f32,
    after: f32,
    along: f32,
    /// The groups around it from the outside in, and for a long edge its own bundle: the
    /// index after the groups.
    path: Vec<usize>,
    bundle: Option<usize>,
    edge: bool,
}

impl Item {
    fn bundles(&self) -> impl Iterator<Item = usize> + '_ {
        self.path.iter().copied().chain(self.bundle)
    }
}

/// A turned or straight edge between two nodes, and its items in the ranks between.
struct Link {
    edge: usize,
    from: usize,
    to: usize,
    turned: bool,
    length: usize,
    items: Vec<usize>,
}

pub fn place(g: &Graph, sizes: &Sizes) -> Result<Layout, Error> {
    let mut links = links(g, sizes);
    turn_cycles(g.nodes.len(), &mut links);
    let mut ranks = ranks(g.nodes.len(), &links);
    if sizes.wrap.is_finite() {
        shorter(g.nodes.len(), &mut links, &mut ranks);
        wrap_ranks(g, sizes, &mut ranks);
    }
    let mut l = Placer::new(g, sizes, links, &ranks)?;
    l.order();
    l.across()?;
    Ok(l.finish())
}

/// The edges between different nodes, those of groups through a node that stands for the group.
fn links(g: &Graph, sizes: &Sizes) -> Vec<Link> {
    // For a group as a start: a node of it that no edge inside leaves; as an end: one that no
    // edge inside enters.
    let mut leaves = vec![false; g.nodes.len()];
    let mut entered = vec![false; g.nodes.len()];
    for e in &g.edges {
        if let (End::Node(a), End::Node(b)) = (e.from, e.to) {
            if a != b && g.nodes[a].group.is_some() && g.nodes[b].group.is_some() {
                leaves[a] = true;
                entered[b] = true;
            }
        }
    }
    let mut first = vec![None; g.groups.len()];
    let mut last = vec![None; g.groups.len()];
    for (n, node) in g.nodes.iter().enumerate() {
        for group in g.ancestors(node.group) {
            if first[group].is_none_or(|f: usize| entered[f] && !entered[n]) {
                first[group] = Some(n);
            }
            if last[group].is_none_or(|f: usize| leaves[f] || !leaves[n]) {
                last[group] = Some(n);
            }
        }
    }
    let mut pairs = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (i, e) in g.edges.iter().enumerate() {
        let from = match e.from {
            End::Node(n) => Some(n),
            End::Group(g) => last[g],
        };
        let to = match e.to {
            End::Node(n) => Some(n),
            End::Group(g) => first[g],
        };
        let (Some(from), Some(to)) = (from, to) else { continue };
        if from == to {
            continue;
        }
        // A label, and a second edge between the same nodes, need a rank of their own.
        let again = !pairs.insert((from.min(to), from.max(to)));
        let least = if again || sizes.labels[i].is_some() { 2 } else { 1 };
        out.push(Link { edge: i, from, to, turned: false, length: e.length.clamp(least, MAX_LENGTH), items: Vec::new() });
    }
    out
}

/// Many links in cycles make one long chain of ranks, a picture hundreds of times wider than a
/// name in it. Then the direction is given up: every link leads towards the most linked node of
/// its part, so that the ranks are few.
fn shorter(nodes: usize, links: &mut [Link], ranks: &mut Vec<usize>) {
    let depth = |ranks: &[usize]| ranks.iter().max().map_or(0, |m| m + 1);
    if (depth(ranks) as f32) < 1.5 * (nodes as f32).sqrt() {
        return;
    }
    let mut near = vec![Vec::new(); nodes];
    for l in links.iter() {
        near[l.from].push(l.to);
        near[l.to].push(l.from);
    }
    let mut hubs: Vec<usize> = (0..nodes).collect();
    hubs.sort_by_key(|&n| std::cmp::Reverse(near[n].len()));
    // The order of a walk around each hub, the near ones first.
    let mut place = vec![usize::MAX; nodes];
    let mut walk = Vec::with_capacity(nodes);
    for hub in hubs {
        if place[hub] != usize::MAX {
            continue;
        }
        let mut next = walk.len();
        place[hub] = next;
        walk.push(hub);
        while next < walk.len() {
            for &n in &near[walk[next]] {
                if place[n] == usize::MAX {
                    place[n] = walk.len();
                    walk.push(n);
                }
            }
            next += 1;
        }
    }
    let away = |l: &Link| place[l.from] < place[l.to];
    let turn = |links: &mut [Link], which: &[bool]| {
        for (l, _) in links.iter_mut().zip(which).filter(|(_, &w)| w) {
            (l.from, l.to, l.turned) = (l.to, l.from, !l.turned);
        }
    };
    let which: Vec<bool> = links.iter().map(away).collect();
    turn(links, &which);
    let few = self::ranks(nodes, links);
    if depth(&few) * 3 < depth(ranks) * 2 {
        *ranks = few;
    } else {
        turn(links, &which);
    }
}

/// The links that leave each node.
fn outgoing(nodes: usize, links: &[Link]) -> Vec<Vec<usize>> {
    let mut out = vec![Vec::new(); nodes];
    for (i, l) in links.iter().enumerate() {
        out[l.from].push(i);
    }
    out
}

/// Turns around the links that go back to a node still being visited, so none close a cycle.
fn turn_cycles(nodes: usize, links: &mut [Link]) {
    let out = outgoing(nodes, links);
    let mut entered = vec![false; nodes];
    for l in links.iter() {
        entered[l.to] = true;
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Seen {
        No,
        Open,
        Done,
    }
    let mut seen = vec![Seen::No; nodes];
    let starts = (0..nodes).filter(|&n| !entered[n]).chain(0..nodes).collect::<Vec<_>>();
    for start in starts {
        if seen[start] != Seen::No {
            continue;
        }
        seen[start] = Seen::Open;
        let mut stack = vec![(start, 0)];
        while let Some((n, i)) = stack.last_mut() {
            let Some(&link) = out[*n].get(*i) else {
                seen[*n] = Seen::Done;
                stack.pop();
                continue;
            };
            *i += 1;
            let to = links[link].to;
            match seen[to] {
                Seen::No => {
                    seen[to] = Seen::Open;
                    stack.push((to, 0));
                }
                Seen::Open => {
                    let l = &mut links[link];
                    std::mem::swap(&mut l.from, &mut l.to);
                    l.turned = true;
                }
                Seen::Done => {}
            }
        }
    }
}

/// The longest way to each node, with nodes that nothing enters moved next to what they enter.
fn ranks(nodes: usize, links: &[Link]) -> Vec<usize> {
    let out = outgoing(nodes, links);
    let mut missing = vec![0; nodes];
    for l in links {
        missing[l.to] += 1;
    }
    let sources: Vec<usize> = (0..nodes).filter(|&n| missing[n] == 0).collect();
    let mut rank = vec![0; nodes];
    let mut ready = sources.clone();
    while let Some(n) = ready.pop() {
        for &l in &out[n] {
            let to = links[l].to;
            rank[to] = rank[to].max(rank[n] + links[l].length);
            missing[to] -= 1;
            if missing[to] == 0 {
                ready.push(to);
            }
        }
    }
    for n in sources {
        if let Some(r) = out[n].iter().map(|&l| rank[links[l].to] - links[l].length).min() {
            rank[n] = r;
        }
    }
    let first = rank.iter().copied().min().unwrap_or(0);
    rank.iter_mut().for_each(|r| *r -= first);
    rank
}

/// Splits the ranks that are too wide. No edge joins nodes of one rank, so every edge still goes
/// from a lower rank to a higher one. Nodes of one group stay next to each other.
fn wrap_ranks(g: &Graph, sizes: &Sizes, ranks: &mut [usize]) {
    let mut order: Vec<usize> = (0..ranks.len()).collect();
    order.sort_by_key(|&n| (ranks[n], g.nodes[n].group, n));
    let (mut rank, mut old, mut width) = (0, None, 0.);
    for n in order {
        let w = sizes.nodes[n].across + GAP;
        if old.is_some_and(|o| o != ranks[n]) || (width > 0. && width + w > sizes.wrap) {
            rank += 1;
            width = 0.;
        }
        old = Some(ranks[n]);
        width += w;
        ranks[n] = rank;
    }
}

struct Placer<'a> {
    g: &'a Graph,
    sizes: &'a Sizes,
    links: Vec<Link>,
    /// The first ones are the nodes.
    items: Vec<Item>,
    /// Neighbours in the rank before and after.
    up: Vec<Vec<usize>>,
    down: Vec<Vec<usize>>,
    /// The items of each rank, in order.
    rows: Vec<Vec<usize>>,
    /// First and last rank of each group.
    reach: Vec<(usize, usize)>,
    /// Groups, then the long edges.
    bundles: usize,
    /// Results: item centers, group borders.
    center: Vec<f32>,
    border: Vec<Span>,
}

impl<'a> Placer<'a> {
    fn new(g: &'a Graph, sizes: &'a Sizes, links: Vec<Link>, ranks: &[usize]) -> Result<Self, Error> {
        let path_of = |group: Option<usize>| {
            let mut p: Vec<usize> = g.ancestors(group).collect();
            p.reverse();
            p
        };
        let items = (0..g.nodes.len())
            .map(|n| Item {
                rank: ranks[n],
                before: sizes.nodes[n].across / 2.,
                after: sizes.nodes[n].across / 2. + sizes.after[n],
                along: sizes.nodes[n].along,
                path: path_of(g.nodes[n].group),
                bundle: None,
                edge: false,
            })
            .collect::<Vec<_>>();
        let nodes = items.len();
        let mut p = Placer {
            g,
            sizes,
            links,
            items,
            up: vec![Vec::new(); nodes],
            down: vec![Vec::new(); nodes],
            rows: Vec::new(),
            reach: vec![(usize::MAX, 0); g.groups.len()],
            bundles: g.groups.len(),
            center: Vec::new(),
            border: vec![Span::default(); g.groups.len()],
        };
        p.add_edges()?;
        p.add_rooms()?;
        let last = p.items.iter().map(|i| i.rank).max().unwrap_or(0);
        p.rows = vec![Vec::new(); last + 1];
        Ok(p)
    }

    fn add(&mut self, item: Item) -> Result<usize, Error> {
        if self.items.len() >= MAX_ITEMS {
            return Err(Error::TooBig);
        }
        self.items.push(item);
        self.up.push(Vec::new());
        self.down.push(Vec::new());
        Ok(self.items.len() - 1)
    }

    /// The items of edges in the ranks they pass.
    fn add_edges(&mut self) -> Result<(), Error> {
        for i in 0..self.links.len() {
            let Link { edge, from, to, .. } = self.links[i];
            let (a, b) = (self.items[from].rank, self.items[to].rank);
            // In the innermost group that holds both ends.
            let (pa, pb) = (&self.items[from].path, &self.items[to].path);
            let path: Vec<usize> = pa.iter().zip(pb).take_while(|(x, y)| x == y).map(|(x, _)| *x).collect();
            let label = self.sizes.labels[edge];
            let middle = (a + b) / 2;
            let bundle = (b > a + 1).then(|| {
                self.bundles += 1;
                self.bundles - 1
            });
            let mut before = from;
            for rank in a + 1..b {
                let size = label.filter(|_| rank == middle).unwrap_or_default();
                let half = size.across / 2.;
                let item = Item { rank, before: half, after: half, along: size.along, path: path.clone(), bundle, edge: true };
                let n = self.add(item)?;
                self.links[i].items.push(n);
                self.down[before].push(n);
                self.up[n].push(before);
                before = n;
            }
            self.down[before].push(to);
            self.up[to].push(before);
        }
        Ok(())
    }

    /// The reach of each group, and an item in the ranks where a group has nothing else.
    fn add_rooms(&mut self) -> Result<(), Error> {
        for i in &self.items {
            for &g in &i.path {
                let r = &mut self.reach[g];
                *r = (r.0.min(i.rank), r.1.max(i.rank));
            }
        }
        let mut has = std::collections::HashSet::new();
        for i in &self.items {
            has.extend(i.path.iter().map(|&g| (g, i.rank)));
        }
        // Inner groups first (they come after their parents): their rooms are the parents' too.
        for g in (0..self.reach.len()).rev() {
            let (a, b) = self.reach[g];
            for rank in a..=b {
                if a == usize::MAX || has.contains(&(g, rank)) {
                    continue;
                }
                let mut path: Vec<usize> = self.g.ancestors(Some(g)).collect();
                path.reverse();
                has.extend(path.iter().map(|&g| (g, rank)));
                self.add(Item { rank, before: 0., after: 0., along: 0., path, bundle: None, edge: true })?;
            }
        }
        Ok(())
    }

    /// Orders the items of every rank: by their neighbours' middle, down and up in turn; the
    /// order with the fewest crossings stays.
    fn order(&mut self) {
        // As declared, edges and rooms near where they come from.
        let mut key: Vec<f32> = (0..self.items.len()).map(|i| i as f32).collect();
        for l in &self.links {
            for &i in &l.items {
                key[i] = (l.from + l.to) as f32 / 2.;
            }
        }
        self.sort_rows(&key);
        let mut best = (self.crossings(), self.rows.clone());
        for sweep in 0..ORDER_SWEEPS {
            if best.0 == 0 {
                break;
            }
            let at = self.positions();
            let mut key = at.clone();
            let mut fresh = at.clone();
            let ranks: Vec<usize> = if sweep % 2 == 0 { (0..self.rows.len()).collect() } else { (0..self.rows.len()).rev().collect() };
            for r in ranks {
                for &i in &self.rows[r] {
                    let near = if sweep % 2 == 0 { &self.up[i] } else { &self.down[i] };
                    if !near.is_empty() {
                        key[i] = near.iter().map(|&n| fresh[n]).sum::<f32>() / near.len() as f32;
                    }
                }
                // What the ranks after this one see: its new order, roughly.
                let mut row = self.rows[r].clone();
                row.sort_by(|a, b| key[*a].total_cmp(&key[*b]));
                let n = row.len() as f32;
                for (k, i) in row.into_iter().enumerate() {
                    fresh[i] = (k as f32 + 0.5) / n;
                }
            }
            self.sort_rows(&key);
            let crossings = self.crossings();
            if crossings < best.0 {
                best = (crossings, self.rows.clone());
            }
        }
        self.rows = best.1;
    }

    /// Each item's place in its rank, 0 to 1.
    fn positions(&self) -> Vec<f32> {
        let mut at = vec![0.; self.items.len()];
        for row in &self.rows {
            for (k, &i) in row.iter().enumerate() {
                at[i] = (k as f32 + 0.5) / row.len() as f32;
            }
        }
        at
    }

    /// Fills the rows in the order of `key`, groups and long edges as wholes by the mean of
    /// their items.
    fn sort_rows(&mut self, key: &[f32]) {
        let mut sums = vec![(0., 0.); self.bundles];
        for (i, item) in self.items.iter().enumerate() {
            for b in item.bundles() {
                sums[b] = (sums[b].0 + key[i], sums[b].1 + 1.);
            }
        }
        let means: Vec<f32> = sums.iter().map(|(s, n)| if *n > 0. { s / n } else { 0. }).collect();
        let bundles = self.bundles;
        // An item among its siblings: its bundles from the outside in, then itself.
        let place = |i: usize| self.items[i].bundles().map(|b| (means[b], b)).chain([(key[i], bundles + i)]);
        let compare = |a: usize, b: usize| {
            let by = |(x, i): (f32, usize), (y, j): (f32, usize)| x.total_cmp(&y).then(i.cmp(&j));
            place(a).zip(place(b)).map(|(x, y)| by(x, y)).find(|o| *o != Ordering::Equal).unwrap_or(Ordering::Equal)
        };
        let mut rows = vec![Vec::new(); self.rows.len()];
        for (i, item) in self.items.iter().enumerate() {
            rows[item.rank].push(i);
        }
        for row in &mut rows {
            row.sort_by(|a, b| compare(*a, *b));
        }
        self.rows = rows;
    }

    /// How many pairs of edges cross between the ranks.
    fn crossings(&self) -> usize {
        let mut at = vec![0; self.items.len()];
        for row in &self.rows {
            for (k, &i) in row.iter().enumerate() {
                at[i] = k;
            }
        }
        let mut total = 0;
        for w in self.rows.windows(2) {
            // Counted from the right with a tree of sums over the lower row.
            let mut tree = vec![0usize; w[1].len() + 1];
            let mut seen = 0;
            for &a in &w[0] {
                let mut ends: Vec<usize> = self.down[a].iter().map(|&b| at[b]).collect();
                ends.sort_unstable();
                for &e in &ends {
                    let (mut before, mut k) = (0, e + 1);
                    while k > 0 {
                        before += tree[k];
                        k &= k - 1;
                    }
                    total += seen - before;
                }
                for &e in &ends {
                    let mut k = e + 1;
                    while k < tree.len() {
                        tree[k] += 1;
                        k += k.isolate_lowest_one();
                    }
                }
                seen += ends.len();
            }
        }
        total
    }

    /// Finds the items' centers and the groups' borders. A solution that keeps every distance
    /// pushing right, averaged with one pushing left, keeps them too.
    fn across(&mut self) -> Result<(), Error> {
        let n = self.items.len();
        let (left, right) = (|g: usize| n + 2 * g, |g: usize| n + 2 * g + 1);
        let vars = n + 2 * self.g.groups.len();
        // (a, b, distance): b is at least that far after a.
        let mut rules: Vec<(usize, usize, f32)> = Vec::new();
        let title = |g: usize| if self.sizes.title_along { 0. } else { self.sizes.titles[g].across };
        for (i, item) in self.items.iter().enumerate() {
            if let Some(&g) = item.path.last() {
                rules.push((left(g), i, PAD + title(g) + item.before));
                rules.push((i, right(g), PAD + item.after));
            }
        }
        for (g, group) in self.g.groups.iter().enumerate() {
            if let Some(p) = group.parent {
                rules.push((left(p), left(g), PAD + title(p)));
                rules.push((right(g), right(p), PAD));
            }
            if self.sizes.title_along {
                rules.push((left(g), right(g), self.sizes.titles[g].across + 2. * PAD));
            }
        }
        for row in &self.rows {
            for w in row.windows(2) {
                let (a, b) = (&self.items[w[0]], &self.items[w[1]]);
                let shared = a.path.iter().zip(&b.path).take_while(|(x, y)| x == y).count();
                let (va, da) = a.path.get(shared).map_or((w[0], a.after), |&g| (right(g), 0.));
                let (vb, db) = b.path.get(shared).map_or((w[1], b.before), |&g| (left(g), 0.));
                let gap = if a.edge && b.edge && va < n && vb < n { EDGE_GAP } else { GAP };
                rules.push((va, vb, da + db + gap));
            }
        }
        let order = topological(vars, &rules).ok_or(Error::TooBig)?;
        let mut after = vec![Vec::new(); vars];
        let mut before = vec![Vec::new(); vars];
        for &(a, b, d) in &rules {
            after[a].push((b, d));
            before[b].push((a, d));
        }
        let push_right = |wish: &[f32]| {
            let mut x = wish.to_vec();
            for &v in &order {
                x[v] = before[v].iter().map(|&(a, d)| x[a] + d).fold(wish[v], f32::max);
            }
            x
        };
        let push_left = |wish: &[f32]| {
            let mut x = wish.to_vec();
            for &v in order.iter().rev() {
                x[v] = after[v].iter().map(|&(b, d)| x[b] - d).fold(wish[v], f32::min);
            }
            x
        };
        let middle = |wish: &[f32]| -> Vec<f32> { push_right(wish).iter().zip(push_left(wish)).map(|(a, b)| (a + b) / 2.).collect() };
        let mut x = middle(&vec![0.; vars]);
        self.shorten(&mut x, &rules, &order);
        // What is left of too small distances.
        x = middle(&x);
        // The borders close in on what the groups hold, wide enough for their titles.
        let solved = x.clone();
        self.hug(&mut x);
        for g in 0..self.g.groups.len() {
            let (mut a, mut b) = (x[left(g)], x[right(g)]);
            let least = if self.sizes.title_along { self.sizes.titles[g].across + 2. * PAD } else { 0. };
            if b - a < least {
                a = ((a + b - least) / 2.).max(solved[left(g)]);
                b = (a + least).min(solved[right(g)]);
                a = b - least;
            }
            self.border[g] = Span { from: a, to: b };
        }
        // A parent holds the borders of its groups, widened ones too.
        for g in (0..self.g.groups.len()).rev() {
            if let Some(p) = self.g.groups[g].parent {
                let inner = self.border[g];
                let b = &mut self.border[p];
                *b = Span { from: b.from.min(inner.from - PAD - title(p)), to: b.to.max(inner.to + PAD) };
            }
        }
        x.truncate(n);
        self.center = x;
        Ok(())
    }

    /// Moves `x` toward the least sum of the edges' squared lengths that keeps the `rules`, with
    /// the method of multipliers: a rule that is broken pushes both its sides apart, by equal
    /// and growing forces. (Moving each side only as far as it has to go is simpler, but then an
    /// edge that leaves a group moves the group more than it pulls it, sweep after sweep.)
    fn shorten(&self, x: &mut [f32], rules: &[(usize, usize, f32)], order: &[usize]) {
        const STIFFNESS: f32 = 2.;
        // Whole steps swing around the solution.
        const STEP: f32 = 0.5;
        // What closes a group's borders in on its items.
        const HUG: f32 = 0.05;
        let n = self.items.len();
        // Of each variable: its neighbours and their pull.
        let mut pulls: Vec<Vec<(usize, f32)>> = vec![Vec::new(); x.len()];
        for (i, near) in self.down.iter().enumerate() {
            for &m in near {
                // Long edges are straightened first.
                let w = 1. + 3. * (u8::from(self.items[i].edge) + u8::from(self.items[m].edge)) as f32;
                pulls[i].push((m, w));
                pulls[m].push((i, w));
            }
        }
        for left in (n..x.len()).step_by(2) {
            pulls[left].push((left + 1, HUG));
            pulls[left + 1].push((left, HUG));
        }
        // Of each variable: its rules, the other side, where that wants it, and from which side.
        let mut held: Vec<Vec<(usize, usize, f32, f32)>> = vec![Vec::new(); x.len()];
        for (k, &(a, b, d)) in rules.iter().enumerate() {
            held[a].push((k, b, -d, -1.));
            held[b].push((k, a, d, 1.));
        }
        let mut force = vec![0f32; rules.len()];
        for sweep in 0..PLACE_SWEEPS {
            for k in 0..order.len() {
                let v = order[if sweep % 2 == 0 { k } else { order.len() - 1 - k }];
                let (mut sum, mut weight) = (0., 0.);
                for &(m, w) in &pulls[v] {
                    sum += x[m] * w;
                    weight += w;
                }
                for &(k, other, distance, side) in &held[v] {
                    let at = x[other] + distance + side * force[k];
                    if side * (at - x[v]) > 0. {
                        sum += at * STIFFNESS;
                        weight += STIFFNESS;
                    }
                }
                if weight > 0. {
                    x[v] += (sum / weight - x[v]) * STEP;
                }
            }
            for (f, &(a, b, d)) in force.iter_mut().zip(rules) {
                *f = (*f + d - (x[b] - x[a])).max(0.);
            }
        }
    }

    /// Sets the groups' borders in `x` right around their items.
    fn hug(&self, x: &mut [f32]) {
        let n = self.items.len();
        let groups = self.g.groups.len();
        let mut spans = vec![(f32::INFINITY, f32::NEG_INFINITY); groups];
        let grow = |g: usize, a: f32, b: f32, spans: &mut Vec<(f32, f32)>| {
            let title = if self.sizes.title_along { 0. } else { self.sizes.titles[g].across };
            spans[g] = (spans[g].0.min(a - PAD - title), spans[g].1.max(b + PAD));
        };
        for (i, item) in self.items.iter().enumerate() {
            if let Some(&g) = item.path.last() {
                grow(g, x[i] - item.before, x[i] + item.after, &mut spans);
            }
        }
        for g in (0..groups).rev() {
            if let Some(p) = self.g.groups[g].parent {
                let (a, b) = spans[g];
                grow(p, a, b, &mut spans);
            }
            (x[n + 2 * g], x[n + 2 * g + 1]) = spans[g];
        }
    }

    fn finish(self) -> Layout {
        let ranks = self.rows.len();
        let mut thick = vec![0f32; ranks];
        for i in &self.items {
            thick[i.rank] = thick[i.rank].max(i.along);
        }
        // How far each group reaches out of its first and last rank, and the room that needs.
        let title = |g: usize| if self.sizes.title_along { self.sizes.titles[g].along } else { 0. };
        let groups = self.g.groups.len();
        let mut out: Vec<(f32, f32)> = (0..groups).map(|g| (PAD + title(g), PAD)).collect();
        for g in (0..groups).rev() {
            let (a, b) = self.reach[g];
            if !self.sizes.title_along {
                let length: f32 = thick[a..=b].iter().sum::<f32>() + (b - a) as f32 * RANK_GAP + out[g].0 + out[g].1;
                out[g].1 += (self.sizes.titles[g].along + 2. * PAD - length).max(0.);
            }
            if let Some(p) = self.g.groups[g].parent {
                if self.reach[p].0 == a {
                    out[p].0 = out[p].0.max(out[g].0 + PAD + title(p));
                }
                if self.reach[p].1 == b {
                    out[p].1 = out[p].1.max(out[g].1 + PAD);
                }
            }
        }
        let (mut room_before, mut room_after) = (vec![0f32; ranks], vec![0f32; ranks]);
        for g in 0..groups {
            let (a, b) = self.reach[g];
            room_before[a] = room_before[a].max(out[g].0);
            room_after[b] = room_after[b].max(out[g].1);
        }
        let mut bands = Vec::with_capacity(ranks);
        let mut at = 0.;
        for r in 0..ranks {
            at += room_before[r];
            bands.push(Span { from: at, to: at + thick[r] });
            at += thick[r] + room_after[r] + RANK_GAP;
        }
        let along = (at - RANK_GAP).max(0.);
        let first = (0..self.items.len())
            .map(|i| self.center[i] - self.items[i].before)
            .chain(self.border.iter().map(|b| b.from))
            .fold(f32::INFINITY, f32::min);
        let first = if first.is_finite() { first } else { 0. };
        let last = (0..self.items.len())
            .map(|i| self.center[i] + self.items[i].after)
            .chain(self.border.iter().map(|b| b.to))
            .fold(first, f32::max);
        let middle = |i: usize| {
            let band = bands[self.items[i].rank];
            (self.center[i] - first, (band.from + band.to) / 2.)
        };
        let mut routes = vec![Route::default(); self.sizes.labels.len()];
        for l in &self.links {
            let mut points = Vec::with_capacity(l.items.len() * 2 + 4);
            let (a, b) = (middle(l.from), middle(l.to));
            points.push((a.0, a.1 + self.items[l.from].along / 2.));
            points.push((a.0, bands[self.items[l.from].rank].to));
            for &i in &l.items {
                let band = bands[self.items[i].rank];
                let x = middle(i).0;
                points.push((x, band.from));
                points.push((x, band.to));
            }
            points.push((b.0, bands[self.items[l.to].rank].from));
            points.push((b.0, b.1 - self.items[l.to].along / 2.));
            if l.turned {
                points.reverse();
            }
            let label = self.sizes.labels[l.edge].and_then(|_| {
                let rank = (self.items[l.from].rank + self.items[l.to].rank) / 2;
                l.items.iter().copied().find(|&i| self.items[i].rank == rank).map(middle)
            });
            routes[l.edge] = Route { points, label };
        }
        Layout {
            nodes: (0..self.g.nodes.len()).map(middle).collect(),
            groups: (0..groups)
                .map(|g| {
                    let (a, b) = self.reach[g];
                    Area {
                        across: Span { from: self.border[g].from - first, to: self.border[g].to - first },
                        along: Span { from: bands[a].from - out[g].0, to: bands[b].to + out[g].1 },
                    }
                })
                .collect(),
            routes,
            across: last - first,
            along,
        }
    }
}

/// The variables so that every rule goes forward; None when the rules form a cycle.
fn topological(vars: usize, rules: &[(usize, usize, f32)]) -> Option<Vec<usize>> {
    let mut missing = vec![0; vars];
    let mut after = vec![Vec::new(); vars];
    for &(a, b, _) in rules {
        missing[b] += 1;
        after[a].push(b);
    }
    let mut order: Vec<usize> = (0..vars).filter(|&v| missing[v] == 0).collect();
    let mut next = 0;
    while let Some(&v) = order.get(next) {
        next += 1;
        for &b in &after[v] {
            missing[b] -= 1;
            if missing[b] == 0 {
                order.push(b);
            }
        }
    }
    (order.len() == vars).then_some(order)
}
