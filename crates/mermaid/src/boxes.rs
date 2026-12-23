//! Pictures of what the IDE knows itself: the tables of a database with their columns, the
//! files of a project. Boxes with rows, joined by edges that may start and end at a row, laid
//! out from left to right with the same layout as flowcharts. What it gives keeps every box
//! and edge apart, so a view can look for the one under the mouse and light it up.

use crate::graph::{Direction, Edge, End, Form, Graph, Group, Line, Node, Tip};
use crate::layout::{place, Layout, Size, Sizes};
use crate::scene::pt;
use crate::shapes::{polyline, tip_at};
use crate::text::Label;
use crate::{Align, Diagram, Error, Ink, Measure, Point, Rect, Segment, Shape, Stroke};

pub const EDGE_WIDTH: f32 = 1.4;
const TITLE_SIZE: f32 = 13.;
const ROW_SIZE: f32 = 12.;
const TITLE_H: f32 = 26.;
const ROW_H: f32 = 19.;
const PAD: f32 = 10.;
/// Between a row's text and its detail.
const DETAIL_GAP: f32 = 14.;
/// Longer texts are cut.
const MAX_TEXT: f32 = 230.;
/// The room of a key mark before a row's text.
const MARK_W: f32 = 14.;
const MARGIN: f32 = 16.;
/// Between boxes without edges, and between parts that no edge joins.
const GAP: f32 = 24.;
const PART_GAP: f32 = 48.;
/// How far an edge from a box to itself goes out of it.
const LOOP: f32 = 16.;
/// Width to height the picture aims at.
const ASPECT: f32 = 1.6;

/// A mark before a row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    None,
    /// Part of the primary key.
    Primary,
    /// Part of a foreign key.
    Foreign,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoxRow {
    pub text: String,
    /// In a second column, muted.
    pub detail: String,
    pub mark: Mark,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoxNode {
    pub title: String,
    pub rows: Vec<BoxRow>,
    pub group: Option<usize>,
    /// Something is wrong with it.
    pub alert: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoxEdge {
    pub from: usize,
    pub to: usize,
    /// The rows it joins; None for the title.
    pub from_row: Option<usize>,
    pub to_row: Option<usize>,
    pub alert: bool,
    pub dotted: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoxGraph {
    pub nodes: Vec<BoxNode>,
    /// Titles of the frames around nodes.
    pub groups: Vec<String>,
    pub edges: Vec<BoxEdge>,
}

/// A laid out [`BoxGraph`]; the indexes are those of the graph.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoxPicture {
    pub width: f32,
    pub height: f32,
    pub nodes: Vec<Rect>,
    /// None for a group without nodes.
    pub groups: Vec<Option<Rect>>,
    /// The way of each edge, and its shapes with the arrow.
    pub routes: Vec<Vec<Point>>,
    pub group_shapes: Vec<Shape>,
    pub edge_shapes: Vec<Vec<Shape>>,
    pub node_shapes: Vec<Vec<Shape>>,
}

impl BoxPicture {
    /// Everything as one list of shapes, for an export.
    pub fn diagram(&self) -> Diagram {
        let parts = self.edge_shapes.iter().chain(&self.node_shapes).flatten();
        Diagram { width: self.width, height: self.height, shapes: self.group_shapes.iter().chain(parts).cloned().collect() }
    }
}

/// `text` cut to `max` with an ellipsis, and its width.
fn fit(text: &str, size: f32, bold: bool, max: f32, measure: Measure) -> (String, f32) {
    let w = measure(text, size, bold);
    if w <= max {
        return (text.to_string(), w);
    }
    let dots = measure("…", size, bold);
    let (mut out, mut at) = (String::new(), 0.);
    for c in text.chars() {
        let mut b = [0; 4];
        let cw = measure(c.encode_utf8(&mut b), size, bold);
        if at + cw + dots > max {
            break;
        }
        out.push(c);
        at += cw;
    }
    out.push('…');
    (out, at + dots)
}

/// The texts of a box, cut, and its size.
struct Sized {
    title: String,
    rows: Vec<(String, String)>,
    /// The width of the first column.
    column: f32,
    w: f32,
    h: f32,
}

impl Sized {
    fn new(n: &BoxNode, measure: Measure) -> Self {
        let (title, title_w) = fit(&n.title, TITLE_SIZE, true, MAX_TEXT, measure);
        let (mut column, mut details) = (0f32, 0f32);
        let marks = n.rows.iter().any(|r| r.mark != Mark::None);
        let rows = n
            .rows
            .iter()
            .map(|r| {
                let (text, w) = fit(&r.text, ROW_SIZE, false, MAX_TEXT, measure);
                let (detail, dw) = fit(&r.detail, ROW_SIZE, false, MAX_TEXT / 2., measure);
                column = column.max(w);
                details = details.max(dw);
                (text, detail)
            })
            .collect::<Vec<_>>();
        if marks {
            column += MARK_W;
        }
        let row_w = column + if details > 0. { DETAIL_GAP + details } else { 0. };
        let h = TITLE_H + if rows.is_empty() { 0. } else { rows.len() as f32 * ROW_H + 6. };
        Sized { title, rows, column, w: (title_w.max(row_w) + PAD * 2.).max(70.).ceil(), h }
    }
}

/// The middle of a row (or of the title) from the top of its box.
fn row_y(row: Option<usize>) -> f32 {
    row.map_or(TITLE_H / 2., |r| TITLE_H + 3. + (r as f32 + 0.5) * ROW_H)
}

/// What is laid out as one box: a real one, or all boxes of a group that no edge touches, as a
/// block of columns.
enum Unit {
    One(usize),
    Block(Vec<(usize, Point)>),
}

/// Boxes in columns of about equal height; their places in the block, and its size.
fn block(nodes: &[usize], sized: &[Sized]) -> (Vec<(usize, Point)>, f32, f32) {
    let area: f32 = nodes.iter().map(|&n| (sized[n].w + GAP) * (sized[n].h + GAP)).sum();
    let tallest = nodes.iter().map(|&n| sized[n].h).fold(0., f32::max);
    let limit = (area / ASPECT).sqrt().max(tallest);
    let (mut x, mut y, mut wide, mut high) = (0f32, 0f32, 0f32, 0f32);
    let mut out = Vec::new();
    for &n in nodes {
        let s = &sized[n];
        if y > 0. && y + s.h > limit {
            (x, y, wide) = (x + wide + GAP, 0., 0.);
        }
        out.push((n, pt(x, y)));
        wide = wide.max(s.w);
        y += s.h;
        high = high.max(y);
        y += GAP;
    }
    (out, x + wide, high)
}

/// Lays out `g`. The time grows with the number of boxes and of ranks that edges pass; meant
/// for a background thread.
pub fn boxes(g: &BoxGraph, measure: Measure) -> Result<BoxPicture, Error> {
    if g.nodes.is_empty() {
        return Err(Error::Empty);
    }
    let sized: Vec<Sized> = g.nodes.iter().map(|n| Sized::new(n, measure)).collect();
    let mut p = BoxPicture { nodes: vec![Rect::default(); g.nodes.len()], groups: vec![None; g.groups.len()], routes: vec![Vec::new(); g.edges.len()], ..Default::default() };
    let mut parts: Vec<Part> = parts(g).into_iter().map(|nodes| Part::new(g, &nodes, &sized, measure)).collect::<Result<_, _>>()?;
    pack(&mut parts);
    for part in &parts {
        part.put(g, &sized, &mut p);
        p.width = p.width.max(part.at.x + part.w + MARGIN);
        p.height = p.height.max(part.at.y + part.h + MARGIN);
    }
    p.draw(g, &sized, measure);
    Ok(p)
}

/// The nodes that edges or a common group join, biggest part first; all others together.
fn parts(g: &BoxGraph) -> Vec<Vec<usize>> {
    let mut root: Vec<usize> = (0..g.nodes.len()).collect();
    fn find(root: &mut [usize], mut n: usize) -> usize {
        while root[n] != n {
            root[n] = root[root[n]];
            n = root[n];
        }
        n
    }
    let mut joined = vec![false; g.nodes.len()];
    let mut first = vec![None; g.groups.len()];
    let mut join = |a: usize, b: usize| {
        let (a, b) = (find(&mut root, a), find(&mut root, b));
        root[a.max(b)] = a.min(b);
    };
    for e in g.edges.iter().filter(|e| e.from != e.to) {
        join(e.from, e.to);
        (joined[e.from], joined[e.to]) = (true, true);
    }
    for (n, node) in g.nodes.iter().enumerate() {
        if let Some(group) = node.group {
            join(n, *first[group].get_or_insert(n));
            joined[n] = true;
        }
    }
    let mut of: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    let mut lone = Vec::new();
    for (n, &joined) in joined.iter().enumerate() {
        if joined {
            of.entry(find(&mut root, n)).or_default().push(n);
        } else {
            lone.push(n);
        }
    }
    let mut out: Vec<Vec<usize>> = of.into_values().collect();
    out.sort_by_key(|p| std::cmp::Reverse(p.len()));
    out.extend((!lone.is_empty()).then_some(lone));
    out
}

/// One part of the picture, laid out by itself.
struct Part {
    units: Vec<Unit>,
    layout: Layout,
    /// The graph's groups and edges in it, in the layout's order.
    groups: Vec<usize>,
    edges: Vec<usize>,
    sizes: Vec<(f32, f32)>,
    w: f32,
    h: f32,
    at: Point,
}

impl Part {
    fn new(g: &BoxGraph, nodes: &[usize], sized: &[Sized], measure: Measure) -> Result<Self, Error> {
        let mut unit_of = vec![usize::MAX; g.nodes.len()];
        let mut inside = vec![false; g.nodes.len()];
        nodes.iter().for_each(|&n| inside[n] = true);
        let edges: Vec<usize> = (0..g.edges.len()).filter(|&e| inside[g.edges[e].from]).collect();
        let mut touched = vec![false; g.nodes.len()];
        for e in edges.iter().map(|&e| &g.edges[e]).filter(|e| e.from != e.to) {
            (touched[e.from], touched[e.to]) = (true, true);
        }
        let mut units = Vec::new();
        let mut sizes = Vec::new();
        let mut unit_group = Vec::new();
        let mut loose: std::collections::BTreeMap<Option<usize>, Vec<usize>> = Default::default();
        for &n in nodes {
            if touched[n] {
                unit_of[n] = units.len();
                units.push(Unit::One(n));
                sizes.push((sized[n].w, sized[n].h));
                unit_group.push(g.nodes[n].group);
            } else {
                loose.entry(g.nodes[n].group).or_default().push(n);
            }
        }
        for (group, nodes) in loose {
            let (places, w, h) = block(&nodes, sized);
            nodes.iter().for_each(|&n| unit_of[n] = units.len());
            units.push(Unit::Block(places));
            sizes.push((w, h));
            unit_group.push(group);
        }
        let mut groups: Vec<usize> = unit_group.iter().copied().flatten().collect();
        groups.sort_unstable();
        groups.dedup();
        let local = |group: Option<usize>| group.and_then(|x| groups.binary_search(&x).ok());
        let empty = || Label { lines: Vec::new(), w: 0., h: 0., size: TITLE_SIZE, bold: false };
        let titles: Vec<Label> = groups.iter().map(|&i| Label::new(&fit(&g.groups[i], TITLE_SIZE, false, MAX_TEXT, measure).0, TITLE_SIZE, false, measure)).collect();
        let graph = Graph {
            direction: Direction::Right,
            nodes: unit_group.iter().map(|&x| Node { label: empty(), form: Form::Rect, group: local(x) }).collect(),
            groups: titles.iter().map(|t| Group { title: t.clone(), parent: None }).collect(),
            edges: edges
                .iter()
                .map(|&e| {
                    let e = &g.edges[e];
                    let (from, to) = (End::Node(unit_of[e.from]), End::Node(unit_of[e.to]));
                    Edge { from, to, label: None, line: Line::Solid, tail: Tip::None, head: Tip::Arrow, length: 1 }
                })
                .collect(),
        };
        let area: f32 = sizes.iter().map(|(w, h)| (w + GAP) * (h + GAP)).sum();
        let layout = place(
            &graph,
            &Sizes {
                nodes: sizes.iter().map(|&(w, h)| Size { across: h, along: w }).collect(),
                after: vec![0.; units.len()],
                labels: vec![None; edges.len()],
                titles: titles.iter().map(|t| Size { across: t.h + 2., along: t.w }).collect(),
                title_along: false,
                // Room for the edges makes the picture about twice as wide as its boxes.
                wrap: (area * 2. / ASPECT).sqrt().max(700.),
            },
        )?;
        let (w, h) = (layout.along, layout.across);
        Ok(Part { units, groups, edges, sizes, w, h, layout, at: Point::default() })
    }

    /// Writes the places of its boxes, groups and edges into the picture.
    fn put(&self, g: &BoxGraph, sized: &[Sized], p: &mut BoxPicture) {
        let xy = |(across, along): (f32, f32)| pt(self.at.x + along, self.at.y + across);
        for (u, unit) in self.units.iter().enumerate() {
            let r = Rect::around(xy(self.layout.nodes[u]), self.sizes[u].0, self.sizes[u].1);
            match unit {
                Unit::One(n) => p.nodes[*n] = r,
                Unit::Block(places) => {
                    for (n, at) in places {
                        p.nodes[*n] = Rect { x: r.x + at.x, y: r.y + at.y, w: sized[*n].w, h: sized[*n].h };
                    }
                }
            }
        }
        for (i, &group) in self.groups.iter().enumerate() {
            let a = self.layout.groups[i];
            let c = xy((a.across.from, a.along.from));
            p.groups[group] = Some(Rect { x: c.x, y: c.y, w: a.along.to - a.along.from, h: a.across.to - a.across.from });
        }
        for (i, &edge) in self.edges.iter().enumerate() {
            let e = &g.edges[edge];
            let (from, to) = (p.nodes[e.from], p.nodes[e.to]);
            let (y1, y2) = (from.y + row_y(e.from_row), to.y + row_y(e.to_row));
            if e.from == e.to {
                let x = from.right();
                // Two edges of one row to itself would be a dot.
                let y2 = if (y1 - y2).abs() < 1. { y2 + 6. } else { y2 };
                p.routes[edge] = vec![pt(x, y1), pt(x + LOOP, y1), pt(x + LOOP, y2), pt(x, y2)];
                continue;
            }
            let mut way = self.layout.routes[i].points.clone();
            let n = way.len();
            if n >= 4 {
                // It leaves and enters at the rows, not at the middle of the boxes.
                (way[0].0, way[1].0) = (y1 - self.at.y, y1 - self.at.y);
                (way[n - 2].0, way[n - 1].0) = (y2 - self.at.y, y2 - self.at.y);
            }
            let mut points: Vec<Point> = polyline(&way).into_iter().map(xy).collect();
            points.dedup_by(|a, b| (a.x - b.x).abs() + (a.y - b.y).abs() < 0.01);
            p.routes[edge] = points;
        }
    }
}

/// Puts the parts next to and under each other, in rows of about the picture's width.
fn pack(parts: &mut [Part]) {
    let area: f32 = parts.iter().map(|p| (p.w + PART_GAP) * (p.h + PART_GAP)).sum();
    let widest = parts.iter().map(|p| p.w).fold(0., f32::max);
    let limit = MARGIN + (area * ASPECT).sqrt().max(widest);
    let (mut x, mut y, mut high) = (MARGIN, MARGIN, 0f32);
    for p in parts {
        if x > MARGIN && x + p.w > limit {
            (x, y, high) = (MARGIN, y + high + PART_GAP, 0.);
        }
        p.at = pt(x, y);
        x += p.w + PART_GAP;
        high = high.max(p.h);
    }
}

impl BoxPicture {
    fn draw(&mut self, g: &BoxGraph, sized: &[Sized], measure: Measure) {
        let mut d = Diagram::default();
        for (title, r) in g.groups.iter().zip(&self.groups).filter_map(|(t, r)| Some((t, (*r)?))) {
            d.rect(r, 6., Some(Ink::GroupFill), Stroke::new(Ink::GroupStroke, 1.));
            let text = fit(title, TITLE_SIZE, false, (r.w - PAD * 2.).max(40.), measure).0;
            let at = pt(r.x + PAD, r.y + 16.);
            d.shapes.push(Shape::Text { at, align: Align::Left, text, size: TITLE_SIZE, bold: false, ink: Ink::Muted });
        }
        self.group_shapes = std::mem::take(&mut d.shapes);
        for (e, route) in g.edges.iter().zip(&self.routes) {
            let ink = if e.alert { Ink::Alert } else { Ink::Line };
            let mut points = route.clone();
            tip_at(&mut d, &mut points, Tip::Arrow, ink);
            if let Some((first, rest)) = points.split_first() {
                let path = std::iter::once(Segment::Move(*first)).chain(rest.iter().map(|p| Segment::Line(*p))).collect();
                d.path(path, None, Some(Stroke { ink, width: EDGE_WIDTH, dashed: e.dotted }));
            }
            self.edge_shapes.push(std::mem::take(&mut d.shapes));
        }
        for ((n, s), r) in g.nodes.iter().zip(sized).zip(&self.nodes) {
            let (fill, stroke) = if n.alert { (Ink::AlertFill, Ink::Alert) } else { (Ink::NodeFill, Ink::NodeStroke) };
            d.rect(*r, 5., Some(fill), Stroke::new(stroke, 1.2));
            if !s.rows.is_empty() {
                // The rows on paper, under a tinted title.
                let body = Rect { x: r.x + 1.2, y: r.y + TITLE_H, w: r.w - 2.4, h: r.h - TITLE_H - 4. };
                d.rect(body, 0., Some(Ink::Paper), None);
            }
            let title = pt(r.x + PAD, r.y + TITLE_H / 2.);
            d.shapes.push(Shape::Text { at: title, align: Align::Left, text: s.title.clone(), size: TITLE_SIZE, bold: true, ink: Ink::Text });
            let marks = n.rows.iter().any(|r| r.mark != Mark::None);
            for (i, (row, (text, detail))) in n.rows.iter().zip(&s.rows).enumerate() {
                let y = r.y + row_y(Some(i));
                let x = r.x + PAD;
                match row.mark {
                    Mark::Primary => d.circle(pt(x + 4., y), 3.5, Some(Ink::NodeStroke), None),
                    Mark::Foreign => d.circle(pt(x + 4., y), 3., None, Stroke::new(Ink::NodeStroke, 1.4)),
                    Mark::None => {}
                }
                let at = pt(x + if marks { MARK_W } else { 0. }, y);
                let mut put = |at: Point, text: &str, ink: Ink| {
                    if !text.is_empty() {
                        d.shapes.push(Shape::Text { at, align: Align::Left, text: text.to_string(), size: ROW_SIZE, bold: false, ink });
                    }
                };
                put(at, text, Ink::Text);
                put(pt(x + s.column + DETAIL_GAP, y), detail, Ink::Muted);
            }
            self.node_shapes.push(std::mem::take(&mut d.shapes));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(t: &str, size: f32, _: bool) -> f32 {
        t.chars().count() as f32 * size * 0.55
    }

    fn table(name: &str, rows: usize) -> BoxNode {
        let rows = (0..rows).map(|i| BoxRow { text: format!("column_{i}"), detail: "integer".into(), mark: if i == 0 { Mark::Primary } else { Mark::None } }).collect();
        BoxNode { title: name.into(), rows, ..Default::default() }
    }

    fn edge(from: usize, to: usize) -> BoxEdge {
        BoxEdge { from, to, ..Default::default() }
    }

    fn overlap(a: &Rect, b: &Rect) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    fn check(g: &BoxGraph) -> BoxPicture {
        let p = boxes(g, &measure).unwrap();
        for (i, a) in p.nodes.iter().enumerate() {
            assert!(a.w > 0. && a.x >= 0. && a.y >= 0. && a.right() <= p.width && a.bottom() <= p.height, "{i}: {a:?} in {}x{}", p.width, p.height);
            for (j, b) in p.nodes.iter().enumerate().skip(i + 1) {
                assert!(!overlap(a, b), "{i} {a:?} over {j} {b:?}");
            }
        }
        for (e, r) in g.edges.iter().zip(&p.routes) {
            let (first, last) = (r[0], r[r.len() - 1]);
            let side = |n: &Rect, p: Point| (p.x - n.x).abs() < 0.1 || (p.x - n.right()).abs() < 0.1;
            assert!(side(&p.nodes[e.from], first) && side(&p.nodes[e.to], last), "{e:?}: {first:?} {last:?}");
            assert!(first.y > p.nodes[e.from].y && first.y < p.nodes[e.from].bottom());
        }
        assert_eq!((p.edge_shapes.len(), p.node_shapes.len()), (g.edges.len(), g.nodes.len()));
        p
    }

    #[test]
    fn three_tables() {
        let mut g = BoxGraph { nodes: vec![table("orders", 4), table("customers", 3), table("items", 5)], groups: vec![], edges: vec![edge(0, 1), edge(2, 0)] };
        g.edges[0].from_row = Some(2);
        g.edges[0].to_row = Some(0);
        let p = check(&g);
        // From the row of `orders` to that of `customers`.
        assert_eq!(p.routes[0][0].y, p.nodes[0].y + row_y(Some(2)));
        assert_eq!(p.routes[0].last().unwrap().y, p.nodes[1].y + row_y(Some(0)));
        // What refers to a table is on its left.
        assert!(p.nodes[2].right() < p.nodes[0].x && p.nodes[0].right() < p.nodes[1].x);
    }

    #[test]
    fn cycles_loops_and_double_edges() {
        let mut g = BoxGraph { nodes: vec![table("a", 3), table("b", 0), table("c", 1)], groups: vec![], edges: vec![edge(0, 1), edge(1, 2), edge(2, 0), edge(0, 1), edge(1, 1), edge(0, 0)] };
        g.edges[5].from_row = Some(1);
        check(&g);
    }

    #[test]
    fn a_hub_with_many_neighbours_is_not_a_tower() {
        let mut g = BoxGraph { nodes: (0..200).map(|i| table(&format!("table_{i}"), 6)).collect(), ..Default::default() };
        g.edges = (1..200).map(|i| edge(i, 0)).collect();
        let p = check(&g);
        assert!(p.height < p.width * 3., "{}x{}", p.width, p.height);
    }

    #[test]
    fn many_cycles_are_not_a_ribbon() {
        let mut g = BoxGraph { nodes: (0..200).map(|i| table(&format!("table_{i}"), 0)).collect(), ..Default::default() };
        g.edges = (1..200).flat_map(|i| [edge(i, i / 3), edge(i, i * 7 % 200)]).filter(|e| e.from != e.to).collect();
        let p = check(&g);
        assert!(p.width < p.height * 4. && p.height < p.width * 4., "{}x{}", p.width, p.height);
        // A chain without cycles keeps its direction.
        let mut g = BoxGraph { nodes: (0..30).map(|i| table(&format!("t{i}"), 0)).collect(), ..Default::default() };
        g.edges = (1..30).map(|i| edge(i - 1, i)).collect();
        let p = check(&g);
        assert!(p.nodes.windows(2).all(|w| w[0].right() < w[1].x));
    }

    #[test]
    fn tables_without_relations_fill_a_block() {
        let g = BoxGraph { nodes: (0..60).map(|i| table(&format!("t{i}"), i % 9)).collect(), ..Default::default() };
        let p = check(&g);
        assert!(p.height < p.width * 2. && p.width < p.height * 4., "{}x{}", p.width, p.height);
    }

    #[test]
    fn groups_hold_their_nodes_only() {
        let mut g = BoxGraph { nodes: (0..40).map(|i| BoxNode { group: Some(i % 5), ..table(&format!("mod_{i}.py"), 0) }).collect(), ..Default::default() };
        g.groups = (0..6).map(|i| format!("folder/{i}")).collect();
        g.edges = (0..30).map(|i| edge(i, (i * 7 + 3) % 38)).filter(|e| e.from != e.to).collect();
        let p = check(&g);
        assert!(p.groups[5].is_none());
        for (n, r) in g.nodes.iter().zip(&p.nodes) {
            for (i, f) in p.groups.iter().enumerate().filter_map(|(i, f)| Some((i, f.as_ref()?))) {
                let inside = r.x >= f.x && r.right() <= f.right() && r.y >= f.y && r.bottom() <= f.bottom();
                assert_eq!(inside, n.group == Some(i), "{} in {i}", n.title);
                assert!(inside || !overlap(r, f));
            }
        }
    }

    #[test]
    fn long_names_are_cut_and_empty_is_an_error() {
        let long = "дуже_довга_назва_таблиці_🎉".repeat(20);
        let p = check(&BoxGraph { nodes: vec![BoxNode { title: long.clone(), rows: vec![BoxRow { text: long.clone(), detail: long, mark: Mark::Foreign }], ..Default::default() }], ..Default::default() });
        assert!(p.width < 500.);
        assert_eq!(boxes(&BoxGraph::default(), &measure), Err(Error::Empty));
    }

    #[test]
    fn a_big_graph_is_quick() {
        let t = std::time::Instant::now();
        let mut g = BoxGraph { nodes: (0..300).map(|i| table(&format!("t{i}"), 8)).collect(), ..Default::default() };
        g.edges = (0..450).map(|i| edge(i % 300, (i * 31 + 7) % 300)).filter(|e| e.from != e.to).collect();
        match boxes(&g, &measure) {
            Ok(_) | Err(Error::TooBig) => {}
            Err(e) => panic!("{e:?}"),
        }
        // A debug build; the view does this off the UI thread.
        assert!(t.elapsed().as_secs() < 30, "{:?}", t.elapsed());
    }
}
