//! The model that flowcharts and state diagrams are parsed into: nodes, nested groups and
//! edges between any of them.

use crate::text::{Label, BODY};
use crate::{Error, Measure, MAX_DEPTH, MAX_EDGES, MAX_NODES};
use std::collections::HashMap;

/// Where the edges point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Down,
    Up,
    Right,
    Left,
}

impl Direction {
    pub fn parse(s: &str) -> Option<Direction> {
        Some(match s {
            "TD" | "TB" => Direction::Down,
            "BT" => Direction::Up,
            "LR" => Direction::Right,
            "RL" => Direction::Left,
            _ => return None,
        })
    }

    pub fn horizontal(self) -> bool {
        matches!(self, Direction::Right | Direction::Left)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Rect,
    Round,
    Stadium,
    Subroutine,
    Cylinder,
    Circle,
    DoubleCircle,
    /// `>text]`: a flag with a notch on the left.
    Flag,
    Rhombus,
    Hexagon,
    /// Parallelograms leaning right (`[/text/]`) and left (`[\text\]`).
    LeanRight,
    LeanLeft,
    /// Trapezoids with the short side on top (`[/text\]`) and at the bottom (`[\text/]`).
    Trapezoid,
    TrapezoidDown,
    /// The start and the end of a state diagram, and its fork / join bar.
    Start,
    End,
    Bar,
    Note,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub label: Label,
    pub form: Form,
    pub group: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub title: Label,
    pub parent: Option<usize>,
}

/// What an edge is attached to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Node(usize),
    Group(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Solid,
    Dotted,
    Thick,
    /// `~~~`: only for the layout.
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tip {
    None,
    Arrow,
    Circle,
    Cross,
}

#[derive(Clone, Debug)]
pub struct Edge {
    pub from: End,
    pub to: End,
    pub label: Option<Label>,
    pub line: Line,
    pub tail: Tip,
    pub head: Tip,
    /// How many ranks it spans at least (a longer arrow in the source).
    pub length: usize,
}

#[derive(Clone, Debug)]
pub struct Graph {
    pub direction: Direction,
    pub nodes: Vec<Node>,
    pub groups: Vec<Group>,
    pub edges: Vec<Edge>,
}

impl Graph {
    /// Whether group `outer` is `inner` or holds it.
    pub fn holds(&self, outer: usize, inner: Option<usize>) -> bool {
        self.ancestors(inner).any(|g| g == outer)
    }

    /// `group` and the groups around it, from the inside out.
    pub fn ancestors(&self, group: Option<usize>) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(group, |&g| self.groups[g].parent)
    }
}

/// Builds a [`Graph`] from statements that name nodes and groups in any order.
pub struct Builder<'a> {
    measure: Measure<'a>,
    direction: Direction,
    ids: HashMap<String, usize>,
    nodes: Vec<Draft>,
    group_ids: HashMap<String, usize>,
    groups: Vec<Group>,
    /// The groups open now, the innermost last.
    open: Vec<usize>,
    edges: Vec<(usize, usize, Edge)>,
}

struct Draft {
    id: String,
    /// Given a text or a form of its own, so not just a group's name in an edge.
    explicit: bool,
    text: Option<Label>,
    form: Form,
    group: Option<usize>,
}

impl<'a> Builder<'a> {
    pub fn new(direction: Direction, measure: Measure<'a>) -> Self {
        Builder {
            measure,
            direction,
            ids: HashMap::new(),
            nodes: Vec::new(),
            group_ids: HashMap::new(),
            groups: Vec::new(),
            open: Vec::new(),
            edges: Vec::new(),
        }
    }

    pub fn set_direction(&mut self, d: Direction) {
        self.direction = d;
    }

    pub fn in_group(&self) -> bool {
        !self.open.is_empty()
    }

    /// The group statements are in now, for names of their own per group.
    pub fn scope(&self) -> usize {
        self.open.last().map_or(0, |g| g + 1)
    }

    /// The node `id`, made at its first mention. It belongs to the innermost group that
    /// mentions it.
    pub fn node(&mut self, id: &str, default: Form) -> Result<usize, Error> {
        let here = self.open.last().copied();
        if let Some(&n) = self.ids.get(id) {
            let old = self.nodes[n].group;
            if old.is_none_or(|g| self.open.contains(&g)) {
                self.nodes[n].group = here.or(old);
            }
            return Ok(n);
        }
        if self.nodes.len() >= MAX_NODES {
            return Err(Error::TooBig);
        }
        self.ids.insert(id.to_string(), self.nodes.len());
        self.nodes.push(Draft { id: id.to_string(), explicit: false, text: None, form: default, group: here });
        Ok(self.nodes.len() - 1)
    }

    pub fn set_text(&mut self, node: usize, raw: &str) -> Result<(), Error> {
        self.nodes[node].text = Some(Label::of(raw, BODY, self.measure)?);
        self.nodes[node].explicit = true;
        Ok(())
    }

    pub fn set_form(&mut self, node: usize, form: Form) {
        self.nodes[node].form = form;
        self.nodes[node].explicit = true;
    }

    pub fn open_group(&mut self, id: &str, title: &str) -> Result<(), Error> {
        if self.open.len() >= MAX_DEPTH || self.groups.len() >= MAX_NODES {
            return Err(Error::TooBig);
        }
        let g = self.groups.len();
        self.groups.push(Group { title: Label::of(title, BODY, self.measure)?, parent: self.open.last().copied() });
        self.group_ids.entry(id.to_string()).or_insert(g);
        self.open.push(g);
        Ok(())
    }

    /// False when no group is open.
    pub fn close_group(&mut self) -> bool {
        self.open.pop().is_some()
    }

    pub fn edge(&mut self, from: usize, to: usize, edge: Edge) -> Result<(), Error> {
        if self.edges.len() >= MAX_EDGES {
            return Err(Error::TooBig);
        }
        self.edges.push((from, to, edge));
        Ok(())
    }

    /// The graph. None when an edge joins a group with something inside it, which the layout
    /// cannot place.
    pub fn finish(self) -> Option<Graph> {
        let Builder { measure, direction, nodes: drafts, group_ids, mut groups, edges, .. } = self;
        // A name that is a group's stands for the group.
        let group_of: Vec<Option<usize>> = drafts.iter().map(|d| if d.explicit { None } else { group_ids.get(&d.id).copied() }).collect();
        let mut filled = vec![false; groups.len()];
        for g in drafts.iter().zip(&group_of).filter(|(_, g)| g.is_none()).filter_map(|(d, _)| d.group) {
            let mut at = Some(g);
            while let Some(g) = at.filter(|&g| !filled[g]) {
                filled[g] = true;
                at = groups[g].parent;
            }
        }
        // An empty group is drawn as a node, and the groups that are left are renumbered.
        let mut nodes = Vec::new();
        let mut group_ends = Vec::with_capacity(groups.len());
        let mut kept = Vec::new();
        for g in 0..groups.len() {
            if filled[g] {
                groups[g].parent = groups[g].parent.and_then(|p| match group_ends[p] {
                    End::Group(p) => Some(p),
                    End::Node(_) => None,
                });
                group_ends.push(End::Group(kept.len()));
                kept.push(groups[g].clone());
            } else {
                group_ends.push(End::Node(nodes.len()));
                let around = groups[g].parent.map(|p| group_ends[p]);
                // Inside another empty group nothing holds it.
                let group = match around {
                    Some(End::Group(p)) => Some(p),
                    _ => None,
                };
                nodes.push(Node { label: groups[g].title.clone(), form: Form::Rect, group });
            }
        }
        let mut ends = Vec::with_capacity(drafts.len());
        for (d, g) in drafts.into_iter().zip(group_of) {
            if let Some(g) = g {
                ends.push(group_ends[g]);
                continue;
            }
            ends.push(End::Node(nodes.len()));
            let label = d.text.unwrap_or_else(|| Label::new(&d.id, BODY, false, measure));
            let group = d.group.and_then(|g| match group_ends[g] {
                End::Group(g) => Some(g),
                End::Node(_) => None,
            });
            nodes.push(Node { label, form: d.form, group });
        }
        let edges = edges.into_iter().map(|(a, b, e)| Edge { from: ends[a], to: ends[b], ..e }).collect::<Vec<_>>();
        let graph = Graph { direction, nodes, groups: kept, edges };
        let around = |e: End| match e {
            End::Node(n) => graph.nodes[n].group,
            End::Group(g) => Some(g),
        };
        let inside = |a: End, b: End| matches!(a, End::Group(g) if graph.holds(g, around(b)));
        graph.edges.iter().all(|e| !inside(e.from, e.to) && !inside(e.to, e.from)).then_some(graph)
    }
}
