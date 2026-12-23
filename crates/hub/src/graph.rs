//! The jobs of a run as a graph: a node per job of the workflow file, a matrix folded into
//! one node, columns by what a job needs.

use crate::runs::{Job, State};
use crate::workflow::{name_fits, JobDef};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// The job's id in the workflow file, or its name when the file does not have it.
    pub id: String,
    pub label: String,
    /// The run's jobs in it, by index; none when it has not started.
    pub jobs: Vec<usize>,
    /// Nodes it waits for, by index, without the ones another of them waits for already.
    pub needs: Vec<usize>,
    pub column: usize,
    pub state: State,
}

impl Node {
    /// It opens to show its jobs one by one.
    pub fn folds(&self) -> bool {
        self.jobs.len() > 1
    }

    /// Start and end over all its jobs.
    pub fn span(&self, jobs: &[Job], now: u64) -> Option<(u64, u64)> {
        let spans = self.jobs.iter().filter_map(|j| jobs.get(*j)?.span(now));
        spans.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }
}

/// The name of a job inside its node: what the matrix put in brackets, or what the called
/// workflow names it.
pub fn short_name<'a>(node: &Node, job: &'a str) -> &'a str {
    let rest = job.strip_prefix(node.label.as_str()).unwrap_or(job);
    let rest = rest.strip_prefix(" / ").unwrap_or(rest);
    match rest.strip_prefix(" (").and_then(|r| r.strip_suffix(')')) {
        Some(inner) => inner,
        None if rest.is_empty() => job,
        None => rest,
    }
}

/// `defs` may be empty (the file could not be read): then every job is a node of its own.
/// `active`: the run goes on, so a job that is not there yet waits.
pub fn build(defs: &[JobDef], jobs: &[Job], active: bool) -> Vec<Node> {
    let mut of_def: Vec<Vec<usize>> = vec![Vec::new(); defs.len()];
    let mut own = Vec::new();
    for (i, j) in jobs.iter().enumerate() {
        match find_def(defs, &j.name) {
            Some(d) => of_def[d].push(i),
            None => own.push(i),
        }
    }
    let mut nodes: Vec<Node> = Vec::new();
    for (d, jobs_here) in defs.iter().zip(of_def) {
        let state = match jobs_here.is_empty() {
            true if active => State::Queued,
            true => State::Skipped,
            false => State::of_all(jobs_here.iter().map(|j| jobs[*j].state)),
        };
        let label = match jobs_here.as_slice() {
            [one] => jobs[*one].name.clone(),
            // A name made of the matrix' values only: the id says more.
            _ => match d.name.split("${{").next().map(|n| n.trim_end_matches([' ', '(', '-', '/', ','])) {
                Some("") | None => d.id.clone(),
                Some(n) => n.to_string(),
            },
        };
        let needs = d.needs.iter().filter_map(|n| defs.iter().position(|o| &o.id == n)).collect();
        nodes.push(Node { id: d.id.clone(), label, jobs: jobs_here, needs, column: 0, state });
    }
    nodes.extend(own.into_iter().map(|j| Node {
        id: jobs[j].name.clone(),
        label: jobs[j].name.clone(),
        jobs: vec![j],
        needs: Vec::new(),
        column: 0,
        state: jobs[j].state,
    }));
    columns(&mut nodes);
    drop_implied(&mut nodes);
    nodes
}

fn find_def(defs: &[JobDef], name: &str) -> Option<usize> {
    let head = name.split(" / ").next().unwrap_or(name);
    let fits = |d: &JobDef| if d.reusable { name_fits(&d.name, head, d.matrix) } else { name_fits(&d.name, name, d.matrix) };
    // A name of values only fits everything: the most literal text wins.
    let literal = |d: &JobDef| if d.name.contains("${{") { d.name.split("${{").map(|p| p.split_once("}}").map_or(p, |r| r.1).len()).sum() } else { usize::MAX };
    (0..defs.len()).filter(|i| fits(&defs[*i])).max_by_key(|i| (literal(&defs[*i]), std::cmp::Reverse(*i)))
}

fn columns(nodes: &mut [Node]) {
    // As many rounds as there are nodes: a file whose jobs need each other in a circle ends too.
    for _ in 0..nodes.len() {
        let mut changed = false;
        for i in 0..nodes.len() {
            let c = nodes[i].needs.iter().map(|n| nodes[*n].column + 1).max().unwrap_or(0).min(nodes.len() - 1);
            changed |= c != nodes[i].column;
            nodes[i].column = c;
        }
        if !changed {
            break;
        }
    }
}

fn drop_implied(nodes: &mut [Node]) {
    let all: Vec<Vec<usize>> = nodes.iter().map(|n| n.needs.clone()).collect();
    for node in nodes.iter_mut() {
        let mut implied = HashSet::new();
        let mut todo: Vec<usize> = node.needs.iter().flat_map(|n| all[*n].iter().copied()).collect();
        while let Some(n) = todo.pop() {
            if implied.insert(n) {
                todo.extend(&all[n]);
            }
        }
        node.needs.retain(|n| !implied.contains(n));
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub struct Metrics {
    pub card_w: f32,
    /// The least a card gets where there is no room for `card_w`.
    pub min_w: f32,
    /// A column with an opened node: the names of its jobs are longer.
    pub open_w: f32,
    pub card_h: f32,
    /// A job in an opened node.
    pub row_h: f32,
    pub gap_x: f32,
    pub gap_y: f32,
}

/// The width of each column and the gap between them, not wider in all than `room` as far as
/// `min_w` allows. Opened columns get what the others can spare.
fn column_widths(opened: &[bool], m: &Metrics, room: f32) -> (Vec<f32>, f32) {
    let all = opened.len() as f32;
    let open = opened.iter().filter(|o| **o).count() as f32;
    let gaps = (all - 1.).max(0.);
    let of = |closed: f32, wide: f32| opened.iter().map(|o| if *o { wide } else { closed }).collect();
    if m.open_w * open + m.card_w * (all - open) + m.gap_x * gaps <= room {
        return (of(m.card_w, m.open_w), m.gap_x);
    }
    let gap = (m.gap_x * 0.7).floor();
    let space = room - gap * gaps;
    let wide = if open > 0. { ((space - m.min_w * (all - open)) / open).clamp(m.min_w, m.open_w).floor() } else { 0. };
    let closed = if all > open { ((space - wide * open) / (all - open)).clamp(m.min_w, m.card_w).floor() } else { 0. };
    (of(closed, wide), gap)
}

/// Where each node stands. In a column the nodes come in the order of what they need, so
/// the lines cross little. `open`: the ids of opened nodes; `room`: the width there is.
pub fn layout(nodes: &[Node], open: &HashSet<String>, m: &Metrics, room: f32) -> Vec<Place> {
    let mut places = vec![Place { x: 0., y: 0., w: m.card_w, h: m.card_h }; nodes.len()];
    let is_open = |n: &Node| n.folds() && open.contains(&n.id);
    let last = nodes.iter().map(|n| n.column).max().unwrap_or(0);
    let opened: Vec<bool> = (0..=last).map(|c| nodes.iter().any(|n| n.column == c && is_open(n))).collect();
    let (widths, gap) = column_widths(&opened, m, room);
    let mut x = 0.;
    for (c, w) in widths.into_iter().enumerate() {
        let mut here: Vec<(f32, usize)> = nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.column == c)
            .map(|(i, n)| {
                let sum: f32 = n.needs.iter().map(|k| places[*k].y).sum();
                (if n.needs.is_empty() { 0. } else { sum / n.needs.len() as f32 }, i)
            })
            .collect();
        here.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut y = 0.;
        for (_, i) in here {
            let n = &nodes[i];
            let h = m.card_h + if is_open(n) { m.row_h * n.jobs.len() as f32 } else { 0. };
            places[i] = Place { x, y, w, h };
            y += h + m.gap_y;
        }
        x += w + gap;
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(id: &str, needs: &[&str], matrix: bool) -> JobDef {
        JobDef { id: id.into(), name: id.into(), needs: needs.iter().map(|n| n.to_string()).collect(), matrix, ..JobDef::default() }
    }

    fn job(name: &str, state: State) -> Job {
        Job { name: name.into(), state, ..Job::default() }
    }

    #[test]
    fn matrix_folds_and_columns() {
        let mut pkg = def("package", &["test", "lint"], false);
        pkg.name = "Package ${{ matrix.os }}".into();
        pkg.matrix = true;
        let defs = [def("lint", &[], false), def("test", &["lint"], true), pkg, def("ship", &["package"], false)];
        let jobs = [
            job("lint", State::Success),
            job("test (3.12)", State::Success),
            job("test (3.13)", State::Failure),
            job("Package linux", State::Skipped),
            job("Scan", State::Success),
        ];
        let g = build(&defs, &jobs, false);
        assert_eq!(g.iter().map(|n| (n.label.as_str(), n.column, n.jobs.len(), n.state)).collect::<Vec<_>>(), [
            ("lint", 0, 1, State::Success),
            ("test", 1, 2, State::Failure),
            ("Package linux", 2, 1, State::Skipped),
            ("ship", 3, 0, State::Skipped),
            ("Scan", 0, 1, State::Success),
        ]);
        // lint → package goes through test already.
        assert_eq!(g[2].needs, [1]);
        assert!(g[1].folds() && !g[0].folds());
        assert_eq!(short_name(&g[1], "test (3.12)"), "3.12");
        assert_eq!(build(&defs, &[], true)[3].state, State::Queued);
    }

    #[test]
    fn called_workflows() {
        let ship = JobDef { reusable: true, ..def("ship", &[], false) };
        let g = build(&[ship], &[job("ship / build", State::Success), job("ship / upload (1)", State::Running)], true);
        assert_eq!((g.len(), g[0].jobs.len(), g[0].state), (1, 2, State::Running));
        assert_eq!(short_name(&g[0], "ship / build"), "build");
    }

    #[test]
    fn literal_names_win() {
        let any = JobDef { name: "${{ matrix.a }}".into(), matrix: true, ..def("any", &[], true) };
        let g = build(&[any, def("lint", &[], false)], &[job("lint", State::Success), job("x", State::Success)], false);
        assert_eq!((g[0].jobs.clone(), g[1].jobs.clone()), (vec![1], vec![0]));
    }

    #[test]
    fn circles_end() {
        let g = build(&[def("a", &["b"], false), def("b", &["a"], false), def("c", &["c", "gone"], false)], &[], false);
        assert_eq!(g.len(), 3);
        assert!(g.iter().all(|n| n.column < 3));
        assert!(build(&[], &[], false).is_empty());
        assert!(layout(&[], &HashSet::new(), &Metrics { card_w: 1., min_w: 1., open_w: 1., card_h: 1., row_h: 1., gap_x: 1., gap_y: 1. }, 0.).is_empty());
    }

    #[test]
    fn places() {
        let g = build(&[def("a", &[], true), def("b", &[], false), def("c", &["b"], false), def("d", &["a"], false)], &[job("a (1)", State::Success), job("a (2)", State::Success)], true);
        let m = Metrics { card_w: 100., min_w: 60., open_w: 150., card_h: 40., row_h: 20., gap_x: 30., gap_y: 10. };
        let open = HashSet::from(["a".to_string()]);
        let p = layout(&g, &open, &m, 1000.);
        assert_eq!((p[0].h, p[1].y), (80., 90.));
        // d needs a, which stands above b: so d stands above c.
        assert_eq!((p[3].x, p[3].y, p[2].y), (180., 0., 50.));
        // Less room: the opened column keeps the most of it, and nothing goes below the least.
        let widths = |open: &HashSet<String>, room: f32| {
            let p = layout(&g, open, &m, room);
            (p[0].w, p[3].x, p[3].w)
        };
        assert_eq!(widths(&open, 231.), (150., 171., 60.));
        assert_eq!(widths(&open, 200.), (119., 140., 60.));
        assert_eq!(widths(&HashSet::new(), 201.), (90., 111., 90.));
        assert_eq!(widths(&HashSet::new(), 10.), (60., 81., 60.));
    }
}
