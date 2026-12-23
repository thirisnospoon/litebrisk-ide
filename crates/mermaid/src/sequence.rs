//! `sequenceDiagram`: the statements become events, the columns get their distances from the
//! texts between them, then the events are drawn from the top down.

use crate::scene::pt;
use crate::text::{Label, Lines, BODY, SMALL};
use crate::{Diagram, Error, Ink, Measure, Point, Rect, Segment, Stroke, MAX_DEPTH, MAX_EDGES};
use std::collections::HashMap;

const MAX_ACTORS: usize = 60;
const MARGIN: f32 = 8.;
/// Between two life lines at least, and between their boxes.
const COLUMN: f32 = 110.;
const BOX_GAP: f32 = 24.;
const GAP: f32 = 14.;
/// Half the width of an activation, and how much a nested one is moved.
const BAR: f32 = 5.;
const LOOP: f32 = 34.;

struct Actor {
    label: Label,
    person: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Head {
    None,
    Filled,
    Open,
    Cross,
}

enum Event {
    Message { from: usize, to: usize, label: Label, dashed: bool, head: Head, both: bool, number: Option<usize> },
    Activate(usize),
    Deactivate(usize),
    /// Over the columns from the first to the second; `side` is -1 or 1 beside a single one.
    Note { from: usize, to: usize, side: i8, label: Label },
    Open { kind: &'static str, label: Label },
    Part { label: Label },
    Close,
}

struct Parser<'a> {
    measure: Measure<'a>,
    ids: HashMap<String, usize>,
    actors: Vec<Actor>,
    events: Vec<Event>,
    /// Activations open now, per actor.
    active: Vec<usize>,
    blocks: Vec<&'static str>,
    /// The number of the next message and the step.
    number: Option<(usize, usize)>,
}

const BLOCKS: &[&str] = &["loop", "alt", "opt", "par", "critical", "break", "rect"];
/// The arrows, longer ones before their beginnings.
const ARROWS: &[(&str, bool, Head, bool)] = &[
    ("<<-->>", true, Head::Filled, true),
    ("<<->>", false, Head::Filled, true),
    ("-->>", true, Head::Filled, false),
    ("->>", false, Head::Filled, false),
    ("--x", true, Head::Cross, false),
    ("-x", false, Head::Cross, false),
    ("--)", true, Head::Open, false),
    ("-)", false, Head::Open, false),
    ("-->", true, Head::None, false),
    ("->", false, Head::None, false),
];

pub fn render(body: Lines, measure: Measure) -> Result<Diagram, Error> {
    let mut p = Parser { measure, ids: HashMap::new(), actors: Vec::new(), events: Vec::new(), active: Vec::new(), blocks: Vec::new(), number: None };
    let mut title = None;
    let mut last = 1;
    for (n, s) in body.statements() {
        last = n;
        if let Some(t) = s.strip_prefix("title").filter(|t| t.starts_with([' ', ':'])) {
            title = Some(crate::text::clean(t.trim_start_matches(':')));
            continue;
        }
        p.statement(s).ok_or(Error::Line(n))??;
        if p.events.len() > MAX_EDGES * 2 || p.actors.len() > MAX_ACTORS {
            return Err(Error::TooBig);
        }
    }
    if !p.blocks.is_empty() {
        return Err(Error::Line(last));
    }
    if p.actors.is_empty() {
        return Err(Error::Empty);
    }
    let mut d = draw(&p.actors, &p.events, measure);
    if let Some(t) = title.filter(|t| !t.is_empty()) {
        d.add_title(&t, measure);
    }
    Ok(d)
}

impl Parser<'_> {
    /// None when the statement is not understood.
    fn statement(&mut self, s: &str) -> Option<Result<(), Error>> {
        let (word, rest) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
        let rest = rest.trim();
        if let Some(kind) = BLOCKS.iter().find(|b| **b == word) {
            if self.blocks.len() >= MAX_DEPTH {
                return Some(Err(Error::TooBig));
            }
            self.blocks.push(kind);
            // The text of a `rect` is its color, and colors are the theme's.
            let text = if *kind == "rect" { "" } else { rest };
            return Some(self.label(text).map(|label| self.events.push(Event::Open { kind, label })));
        }
        match word {
            "participant" | "actor" => {
                let (id, name) = rest.split_once(" as ").unwrap_or((rest, rest));
                let id = id.trim();
                if id.is_empty() || id.contains("@{") {
                    return None;
                }
                let n = match self.actor(id) {
                    Ok(n) => n,
                    Err(e) => return Some(Err(e)),
                };
                self.actors[n].person = word == "actor";
                Some(Label::of(name, BODY, self.measure).map(|l| self.actors[n].label = l))
            }
            "autonumber" => {
                let mut numbers = rest.split_whitespace().map(|n| n.parse::<usize>().ok().filter(|n| *n < 1_000_000));
                self.number = match (rest, numbers.next(), numbers.next()) {
                    ("off", ..) => None,
                    (_, None, _) => Some((1, 1)),
                    (_, Some(start), None) => Some((start?, 1)),
                    (_, Some(start), Some(step)) => Some((start?, step?)),
                };
                Some(Ok(()))
            }
            "activate" | "deactivate" => {
                let n = *self.ids.get(rest)?;
                self.activation(n, word == "activate")?;
                Some(Ok(()))
            }
            "Note" | "note" => self.note(rest),
            "else" | "and" | "option" => {
                let of = match word {
                    "else" => "alt",
                    "and" => "par",
                    _ => "critical",
                };
                (self.blocks.last() == Some(&of)).then(|| self.label(rest).map(|label| self.events.push(Event::Part { label })))
            }
            "end" if rest.is_empty() => {
                self.blocks.pop()?;
                self.events.push(Event::Close);
                Some(Ok(()))
            }
            // Menus of links, and descriptions for screen readers.
            "link" | "links" | "accTitle:" | "accDescr:" => Some(Ok(())),
            "box" | "create" | "destroy" => None,
            _ => self.message(s),
        }
    }

    fn label(&self, raw: &str) -> Result<Label, Error> {
        Label::of(raw, SMALL, self.measure)
    }

    fn actor(&mut self, id: &str) -> Result<usize, Error> {
        if let Some(&n) = self.ids.get(id) {
            return Ok(n);
        }
        let label = Label::of(id, BODY, self.measure)?;
        self.ids.insert(id.to_string(), self.actors.len());
        self.actors.push(Actor { label, person: false });
        self.active.push(0);
        Ok(self.actors.len() - 1)
    }

    /// None when there is nothing to end.
    fn activation(&mut self, n: usize, start: bool) -> Option<()> {
        self.active[n] = if start { self.active[n] + 1 } else { self.active[n].checked_sub(1)? };
        self.events.push(if start { Event::Activate(n) } else { Event::Deactivate(n) });
        Some(())
    }

    fn note(&mut self, s: &str) -> Option<Result<(), Error>> {
        let (place, text) = s.split_once(':')?;
        let (side, who) = [("left of ", -1), ("right of ", 1), ("over ", 0)].iter().find_map(|(p, side)| Some((*side, place.strip_prefix(p)?)))?;
        let mut names = who.split(',').map(str::trim);
        let (a, b) = (names.next()?, names.next());
        if a.is_empty() || b == Some("") || names.next().is_some() || (side != 0 && b.is_some()) {
            return None;
        }
        let ends = self.actor(a).and_then(|a| Ok((a, b.map_or(Ok(a), |b| self.actor(b))?)));
        Some(ends.and_then(|(a, b)| {
            let label = self.label(text)?;
            self.events.push(Event::Note { from: a.min(b), to: a.max(b), side, label });
            Ok(())
        }))
    }

    fn message(&mut self, s: &str) -> Option<Result<(), Error>> {
        let (way, text) = s.split_once(':').unwrap_or((s, ""));
        // The first arrow in the text; at one place the longest.
        let (at, (arrow, dashed, head, both)) =
            way.char_indices().find_map(|(i, _)| ARROWS.iter().find(|a| way[i..].starts_with(a.0)).map(|a| (i, *a)))?;
        let from = way[..at].trim();
        let to = way[at + arrow.len()..].trim();
        let (to, bar) = match to.strip_prefix('+') {
            Some(t) => (t.trim(), Some(true)),
            None => to.strip_prefix('-').map_or((to, None), |t| (t.trim(), Some(false))),
        };
        let name = |n: &str| !n.is_empty() && !n.contains(['<', '>', '+', ',', '"', '(', ')']) && !n.starts_with('-') && !n.ends_with('-');
        if !name(from) || !name(to) {
            return None;
        }
        let ends = self.actor(from).and_then(|a| Ok((a, self.actor(to)?, self.label(text)?)));
        let (from, to, label) = match ends {
            Ok(e) => e,
            Err(e) => return Some(Err(e)),
        };
        let number = self.number.map(|(n, _)| n);
        self.number = self.number.map(|(n, step)| (n.saturating_add(step), step));
        self.events.push(Event::Message { from, to, label, dashed, head, both, number });
        match bar {
            Some(true) => self.activation(to, true)?,
            // `-` ends the activation of the sender.
            Some(false) => self.activation(from, false)?,
            None => {}
        }
        Some(Ok(()))
    }
}

/// The x of every life line and the width they all need: (lines, right edge); the left one is 0.
fn columns(actors: &[Actor], events: &[Event]) -> (Vec<f32>, f32) {
    let half = |i: usize| box_size(&actors[i]).0 / 2.;
    // How far each column is at least from the one before it.
    let mut gaps: Vec<f32> = (1..actors.len()).map(|i| COLUMN.max(half(i - 1) + half(i) + BOX_GAP)).collect();
    let (mut left, mut right) = (half(0), half(actors.len() - 1));
    // Texts between neighbours first: what goes over several columns then finds them wide.
    let mut wide = Vec::new();
    let mut need = |a: usize, b: usize, w: f32| match b - a {
        1 => gaps[a] = gaps[a].max(w),
        _ => wide.push((a, b, w)),
    };
    let last = actors.len() - 1;
    for e in events {
        match e {
            Event::Message { from, to, label, .. } if from == to => {
                let w = LOOP + label.w + 20.;
                if *from == last {
                    right = right.max(w);
                } else {
                    need(*from, from + 1, w + 10.);
                }
            }
            Event::Message { from, to, label, .. } => need(*from.min(to), *from.max(to), label.w + 40.),
            Event::Note { from, to, side: 0, label } if from == to => {
                let w = label.w / 2. + 12.;
                if *from == 0 {
                    left = left.max(w);
                } else {
                    need(from - 1, *from, w + 20.);
                }
                if *from == last {
                    right = right.max(w);
                } else {
                    need(*from, from + 1, w + 20.);
                }
            }
            Event::Note { from, to, side: 0, label } => need(*from, *to, label.w - 20.),
            Event::Note { from, side: -1, label, .. } => {
                if *from == 0 {
                    left = left.max(label.w + 34.);
                } else {
                    need(from - 1, *from, label.w + 44.);
                }
            }
            Event::Note { from, label, .. } => {
                if *from == last {
                    right = right.max(label.w + 34.);
                } else {
                    need(*from, from + 1, label.w + 44.);
                }
            }
            _ => {}
        }
    }
    for (a, b, w) in wide {
        let have: f32 = gaps[a..b].iter().sum();
        let more = (w - have).max(0.) / (b - a) as f32;
        gaps[a..b].iter_mut().for_each(|g| *g += more);
    }
    let mut x = vec![left];
    for g in gaps {
        x.push(x[x.len() - 1] + g);
    }
    let end = x[last] + right;
    (x, end)
}

fn box_size(a: &Actor) -> (f32, f32) {
    if a.person {
        (a.label.w.max(40.) + 8., a.label.h + 44.)
    } else {
        ((a.label.w + 28.).max(76.), a.label.h + 18.)
    }
}

struct Block {
    kind: &'static str,
    label: Label,
    top: f32,
    /// The dividers and their texts.
    parts: Vec<(f32, Label)>,
    depth: usize,
    bottom: f32,
}

fn draw(actors: &[Actor], events: &[Event], measure: Measure) -> Diagram {
    let (mut x, mut right) = columns(actors, events);
    let mut left = 0.;
    // Blocks go around everything, one in another.
    let mut depth = 0usize;
    let mut deepest = 0;
    let mut title_w: f32 = 0.;
    for e in events {
        match e {
            Event::Open { label, .. } => {
                depth += 1;
                deepest = deepest.max(depth);
                title_w = title_w.max(label.w + 120. + depth as f32 * 20.);
            }
            Event::Part { label } => title_w = title_w.max(label.w + 40. + depth as f32 * 20.),
            Event::Close => depth -= 1,
            _ => {}
        }
    }
    let frame = |depth: usize| (deepest + 1 - depth) as f32 * 10.;
    if deepest > 0 {
        left -= frame(1);
        right += frame(1);
    }
    right = right.max(left + title_w);
    let shift = MARGIN - left;
    x.iter_mut().for_each(|x| *x += shift);
    let (left, right) = (MARGIN, right + shift);

    let head_h = actors.iter().map(|a| box_size(a).1).fold(0., f32::max);
    let mut y = MARGIN + head_h + GAP;
    // Drawn in layers: blocks, life lines, bars, messages.
    let (mut lines, mut bars, mut front) = (Diagram::default(), Diagram::default(), Diagram::default());
    let mut blocks: Vec<Block> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut active: Vec<Vec<f32>> = vec![Vec::new(); actors.len()];
    // Where a message that starts or ends an activation was drawn.
    let mut last_y = y;
    let bar = |n: usize, level: usize, from: f32, to: f32| {
        let r = Rect { x: x[n] - BAR + level as f32 * BAR, y: from, w: BAR * 2., h: (to - from).max(6.) };
        (level, r)
    };
    let mut rects: Vec<(usize, Rect)> = Vec::new();
    for e in events {
        match e {
            Event::Message { from, to, label, dashed, head, both, number } => {
                let empty = label.is_empty();
                let at = y + if empty { 14. } else { label.h + 6. };
                let stroke = Some(Stroke { ink: Ink::Line, width: 1.4, dashed: *dashed });
                // From the sides of the activations.
                let level = |n: usize| active[n].len();
                let side = |n: usize, to_right: bool| match (level(n), to_right) {
                    (0, _) => x[n],
                    (l, true) => x[n] + BAR * l as f32,
                    (_, false) => x[n] - BAR,
                };
                if from == to {
                    let a = side(*from, true);
                    let (top, bottom) = (y + 6., y + 6. + label.h.max(18.));
                    let (p, q) = (pt(a, top), pt(a, bottom));
                    let (c, e) = (pt(a + LOOP, top), pt(a + LOOP, bottom));
                    front.path(vec![Segment::Move(p), Segment::Curve(c, e, pt(q.x + if *head == Head::Filled { 8. } else { 0. }, q.y))], None, stroke);
                    tip(&mut front, q, -1., *head);
                    front.label(label, pt(a + LOOP + label.w / 2., (top + bottom) / 2.), Ink::Text);
                    numbered(&mut front, p, *number, measure);
                    last_y = bottom;
                    y = bottom + GAP;
                    continue;
                }
                let right = x[*to] > x[*from];
                let s = if right { 1. } else { -1. };
                let (a, b) = (side(*from, right), side(*to, !right));
                // The line ends inside the filled heads.
                let cut = if *head == Head::Filled { 8. * s } else { 0. };
                front.line(pt(if *both { a + cut } else { a }, at), pt(b - cut, at), stroke);
                tip(&mut front, pt(b, at), s, *head);
                if *both {
                    tip(&mut front, pt(a, at), -s, *head);
                }
                if !empty {
                    front.label(label, pt((a + b) / 2., at - 5. - label.h / 2.), Ink::Text);
                }
                numbered(&mut front, pt(a, at), *number, measure);
                last_y = at;
                y = at + GAP;
            }
            Event::Activate(n) => active[*n].push(last_y),
            Event::Deactivate(n) => {
                if let Some(from) = active[*n].pop() {
                    rects.push(bar(*n, active[*n].len(), from, last_y));
                }
            }
            Event::Note { from, to, side, label } => {
                let (w, h) = (label.w + 20., label.h + 12.);
                let r = match side {
                    -1 => Rect { x: x[*from] - 10. - w, y, w, h },
                    1 => Rect { x: x[*from] + 10., y, w, h },
                    _ if from == to => Rect::around(pt(x[*from], y + h / 2.), w, h),
                    _ => {
                        let middle = (x[*from] + x[*to]) / 2.;
                        Rect::around(pt(middle, y + h / 2.), w.max(x[*to] - x[*from] + 40.), h)
                    }
                };
                front.rect(r, 3., Some(Ink::NoteFill), Stroke::new(Ink::NoteStroke, 1.));
                front.label(label, pt(r.x + r.w / 2., r.y + r.h / 2.), Ink::Text);
                y += h + GAP;
                last_y = y - GAP / 2.;
            }
            Event::Open { kind, label } => {
                open.push(blocks.len());
                blocks.push(Block { kind, label: label.clone(), top: y, parts: Vec::new(), depth: open.len(), bottom: y });
                y += if *kind == "rect" { 8. } else { label.h.max(18.) + 14. };
                last_y = y;
            }
            Event::Part { label } => {
                if let Some(&b) = open.last() {
                    blocks[b].parts.push((y, label.clone()));
                }
                y += label.h.max(8.) + 12.;
                last_y = y;
            }
            Event::Close => {
                if let Some(b) = open.pop() {
                    blocks[b].bottom = y;
                }
                y += GAP;
                last_y = y;
            }
        }
    }
    for (n, a) in active.iter().enumerate() {
        for (level, from) in a.iter().enumerate() {
            rects.push(bar(n, level, *from, y));
        }
    }
    rects.sort_by_key(|r| r.0);
    for (_, r) in rects {
        bars.rect(r, 2., Some(Ink::NodeFill), Stroke::new(Ink::NodeStroke, 1.));
    }

    let mut d = Diagram { width: right + MARGIN, height: y + head_h + MARGIN, shapes: Vec::new() };
    for b in &blocks {
        frame_block(&mut d, &mut front, b, left + (b.depth - 1) as f32 * 10., right - (b.depth - 1) as f32 * 10., measure);
    }
    for (i, a) in actors.iter().enumerate() {
        lines.line(pt(x[i], MARGIN + head_h), pt(x[i], y), Some(Stroke { ink: Ink::GroupStroke, width: 1.2, dashed: true }));
        actor(&mut front, a, x[i], MARGIN + head_h - box_size(a).1);
        actor(&mut front, a, x[i], y);
    }
    d.shapes.extend(lines.shapes);
    d.shapes.extend(bars.shapes);
    d.shapes.extend(front.shapes);
    d
}

/// A block's box goes behind everything, its texts in front.
fn frame_block(back: &mut Diagram, front: &mut Diagram, b: &Block, left: f32, right: f32, measure: Measure) {
    let r = Rect { x: left, y: b.top, w: right - left, h: b.bottom - b.top };
    let line = Stroke::new(Ink::GroupStroke, 1.);
    back.rect(r, 5., Some(Ink::GroupFill), line);
    if b.kind == "rect" {
        return;
    }
    let kind = Label::new(b.kind, SMALL, true, measure);
    let tag = Rect { x: r.x, y: r.y, w: kind.w + 18., h: kind.h + 4. };
    front.rect(tag, 5., Some(Ink::NodeFill), line);
    front.label(&kind, pt(tag.x + tag.w / 2., tag.y + tag.h / 2.), Ink::Text);
    let text = |front: &mut Diagram, l: &Label, x: f32, top: f32| {
        if !l.is_empty() {
            let at = Rect { x, y: top, w: l.w + 8., h: l.h };
            front.rect(at, 3., Some(Ink::GroupFill), None);
            front.label(l, pt(at.x + at.w / 2., at.y + at.h / 2.), Ink::Muted);
        }
    };
    text(front, &b.label, tag.right() + 8., r.y + 3.);
    for (y, l) in &b.parts {
        back.line(pt(r.x, *y), pt(r.right(), *y), Some(Stroke { ink: Ink::GroupStroke, width: 1., dashed: true }));
        text(front, l, r.x + 10., y + 5.);
    }
}

/// The head of a message whose tip is `at`, pointing right (1) or left (-1).
fn tip(d: &mut Diagram, at: Point, s: f32, head: Head) {
    let stroke = Stroke::new(Ink::Line, 1.5);
    match head {
        Head::None => {}
        Head::Filled => d.arrow(at, s, 0., Ink::Line),
        Head::Open => {
            let path = vec![Segment::Move(pt(at.x - 8. * s, at.y - 5.)), Segment::Line(at), Segment::Line(pt(at.x - 8. * s, at.y + 5.))];
            d.path(path, None, stroke);
        }
        Head::Cross => {
            let c = pt(at.x - 7. * s, at.y);
            d.line(pt(c.x - 4., c.y - 4.), pt(c.x + 4., c.y + 4.), stroke);
            d.line(pt(c.x - 4., c.y + 4.), pt(c.x + 4., c.y - 4.), stroke);
        }
    }
}

/// The number of a message, in a circle at its start.
fn numbered(d: &mut Diagram, at: Point, number: Option<usize>, measure: Measure) {
    let Some(n) = number else { return };
    let l = Label::new(&n.to_string(), 10., true, measure);
    let (w, h) = ((l.w + 8.).max(16.), 16.);
    d.rect(Rect::around(at, w, h), h / 2., Some(Ink::Line), None);
    d.label(&l, at, Ink::Paper);
}

fn actor(d: &mut Diagram, a: &Actor, x: f32, top: f32) {
    let (w, h) = box_size(a);
    let line = Stroke::new(Ink::NodeStroke, 1.4);
    if !a.person {
        let r = Rect { x: x - w / 2., y: top, w, h };
        d.rect(r, 5., Some(Ink::NodeFill), line);
        d.label(&a.label, pt(x, top + h / 2.), Ink::Text);
        return;
    }
    d.circle(pt(x, top + 8.), 6.5, Some(Ink::NodeFill), line);
    let body = [((0., 14.5), (0., 27.)), ((-10., 19.), (10., 19.)), ((0., 27.), (-8., 38.)), ((0., 27.), (8., 38.))];
    for (p, q) in body {
        d.line(pt(x + p.0, top + p.1), pt(x + q.0, top + q.1), line);
    }
    d.label(&a.label, pt(x, top + 41. + a.label.h / 2.), Ink::Text);
}
