//! Turns a laid out [`Graph`] into shapes.

use crate::graph::{Direction, End, Form, Graph, Line, Tip};
use crate::layout::{place, Layout, Size, Sizes};
use crate::scene::{pt, ARROW};
use crate::text::Label;
use crate::{Diagram, Error, Ink, Point, Rect, Segment, Stroke};

const MARGIN: f32 = 8.;
/// How far a loop goes out of its node.
const LOOP: f32 = 26.;
/// The cap of a cylinder.
const CAP: f32 = 7.;

/// Width and height of a node.
fn node_size(form: Form, l: &Label, horizontal: bool) -> (f32, f32) {
    let (w, h) = (l.w.max(14.), l.h.max(20.));
    match form {
        Form::Rect | Form::Round => (w + 32., h + 20.),
        Form::Note => (w + 24., h + 14.),
        Form::Stadium => (w + h + 20., h + 18.),
        Form::Subroutine => (w + 44., h + 20.),
        Form::Cylinder => (w + 32., h + 20. + CAP * 2.),
        Form::Circle | Form::DoubleCircle => {
            let d = w.hypot(h) + if form == Form::Circle { 14. } else { 24. };
            (d, d)
        }
        Form::Flag => (w + 30. + h / 2., h + 18.),
        // The text's box fits a rhombus when w / W + h / H <= 1.
        Form::Rhombus => {
            let tall = h * 2. + 24.;
            ((w / (1. - h / tall) + 18.).max(tall), tall)
        }
        Form::Hexagon => (w + 28. + h * 0.8, h + 20.),
        Form::LeanRight | Form::LeanLeft | Form::Trapezoid | Form::TrapezoidDown => (w + 24. + slant(h + 18.) * 2., h + 18.),
        Form::Start => (18., 18.),
        Form::End => (22., 22.),
        Form::Bar if horizontal => (6., 64.),
        Form::Bar => (64., 6.),
    }
}

fn slant(h: f32) -> f32 {
    h * 0.32
}

pub fn draw(g: &Graph) -> Result<Diagram, Error> {
    let horizontal = g.direction.horizontal();
    let turn = |(w, h): (f32, f32)| if horizontal { Size { across: h, along: w } } else { Size { across: w, along: h } };
    let boxes: Vec<(f32, f32)> = g.nodes.iter().map(|n| node_size(n.form, &n.label, horizontal)).collect();
    let mut after = vec![0f32; g.nodes.len()];
    for e in g.edges.iter().filter(|e| e.from == e.to) {
        if let End::Node(n) = e.from {
            let label = e.label.as_ref().map_or(0., |l| if horizontal { l.h } else { l.w + 8. });
            after[n] = after[n].max(LOOP + label);
        }
    }
    let titles = g.groups.iter().map(|g| if g.title.is_empty() { Size::default() } else { turn((g.title.w, g.title.h + 2.)) }).collect();
    let sizes = Sizes {
        nodes: boxes.iter().map(|b| turn(*b)).collect(),
        after,
        labels: g.edges.iter().map(|e| e.label.as_ref().map(|l| turn((l.w + 10., l.h + 4.)))).collect(),
        titles,
        title_along: !horizontal,
        wrap: f32::INFINITY,
    };
    let l = place(g, &sizes)?;
    let mut p = Painter { g, boxes, l, d: Diagram::default() };
    // An up or left diagram is a down or right one seen in a mirror, but titles stay on top.
    (p.d.width, p.d.height) = if horizontal { (p.l.along, p.l.across) } else { (p.l.across, p.l.along) };
    p.d.width += MARGIN * 2.;
    p.d.height += MARGIN * 2.;
    p.groups();
    p.edges();
    p.titles();
    p.nodes();
    Ok(p.d)
}

/// A layout's route as a fine polyline: straight where the way keeps its place across, curves
/// between.
pub(crate) fn polyline(way: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    for w in way.windows(2) {
        let (a, b) = (w[0], w[1]);
        if (a.0 - b.0).abs() < 0.5 {
            out.extend([a, b]);
            continue;
        }
        // Leaves and arrives along the edges' direction.
        let middle = (a.1 + b.1) / 2.;
        out.extend((0..=CURVE_STEPS).map(|k| {
            let t = k as f32 / CURVE_STEPS as f32;
            let s = 1. - t;
            let mix = |p: f32, q: f32, r: f32, u: f32| s * s * s * p + 3. * s * s * t * q + 3. * s * t * t * r + t * t * t * u;
            (mix(a.0, a.0, b.0, b.0), mix(a.1, middle, middle, b.1))
        }));
    }
    out
}

/// Draws the tip at the end of `points` and shortens the line to where the tip starts.
pub(crate) fn tip_at(d: &mut Diagram, points: &mut Vec<Point>, tip: Tip, ink: Ink) {
    let Some(&end) = points.last() else { return };
    if tip == Tip::None {
        return;
    }
    let length = if tip == Tip::Circle { 8. } else { ARROW };
    let Some(i) = points.iter().rposition(|p| (p.x - end.x).hypot(p.y - end.y) >= length) else { return };
    // The point at that distance from the end, on the piece that crosses it.
    let (a, b) = (points[i], points[i + 1]);
    let (da, db) = ((a.x - end.x).hypot(a.y - end.y), (b.x - end.x).hypot(b.y - end.y));
    let t = if da > db { (da - length) / (da - db) } else { 0. };
    let base = pt(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
    let (dx, dy) = ((end.x - base.x) / length, (end.y - base.y) / length);
    match tip {
        Tip::Arrow => {
            points.truncate(i + 1);
            // A little into the head, so no gap shows.
            points.push(pt(base.x + dx, base.y + dy));
            d.arrow(end, dx, dy, ink);
        }
        Tip::Circle => {
            points.truncate(i + 1);
            points.push(base);
            d.circle(pt(end.x - dx * 4., end.y - dy * 4.), 4., Some(Ink::Paper), Stroke::new(ink, 1.4));
        }
        Tip::Cross => {
            let c = pt(end.x - dx * 6., end.y - dy * 6.);
            for s in [1., -1.] {
                let (x, y) = ((dx + s * dy) * 3.6, (dy - s * dx) * 3.6);
                d.line(pt(c.x - x, c.y - y), pt(c.x + x, c.y + y), Stroke::new(ink, 1.6));
            }
        }
        Tip::None => {}
    }
}

struct Painter<'a> {
    g: &'a Graph,
    boxes: Vec<(f32, f32)>,
    l: Layout,
    d: Diagram,
}

impl Painter<'_> {
    fn xy(&self, (across, along): (f32, f32)) -> Point {
        let p = match self.g.direction {
            Direction::Down => pt(across, along),
            Direction::Up => pt(across, self.l.along - along),
            Direction::Right => pt(along, across),
            Direction::Left => pt(self.l.along - along, across),
        };
        pt(p.x + MARGIN, p.y + MARGIN)
    }

    fn group_rect(&self, g: usize) -> Rect {
        let a = self.l.groups[g];
        let (p, q) = (self.xy((a.across.from, a.along.from)), self.xy((a.across.to, a.along.to)));
        Rect { x: p.x.min(q.x), y: p.y.min(q.y), w: (p.x - q.x).abs(), h: (p.y - q.y).abs() }
    }

    fn groups(&mut self) {
        for i in 0..self.g.groups.len() {
            self.d.rect(self.group_rect(i), 6., Some(Ink::GroupFill), Stroke::new(Ink::GroupStroke, 1.));
        }
    }

    /// Over the edges, which may cross them.
    fn titles(&mut self) {
        for (i, g) in self.g.groups.iter().enumerate().filter(|(_, g)| !g.title.is_empty()) {
            let r = self.group_rect(i);
            // Its own room is at the start of the edges' direction: the bottom of an upward one.
            let y = if self.g.direction == Direction::Up { r.bottom() - 8. - g.title.h / 2. } else { r.y + 8. + g.title.h / 2. };
            let at = pt(r.x + r.w / 2., y);
            self.d.rect(Rect::around(at, g.title.w + 8., g.title.h), 3., Some(Ink::GroupFill), None);
            self.d.label(&g.title, at, Ink::Muted);
        }
    }

    fn node_center(&self, n: usize) -> Point {
        self.xy(self.l.nodes[n])
    }

    fn edges(&mut self) {
        let mut labels = Vec::new();
        for (i, e) in self.g.edges.iter().enumerate() {
            if e.line == Line::Hidden {
                continue;
            }
            let (points, label) = match (e.from, e.to) {
                (End::Node(a), End::Node(b)) if a == b => self.loop_points(a, e.label.as_ref()),
                _ => (self.route_points(i), self.l.routes[i].label.map(|p| self.xy(p))),
            };
            self.edge(points, e.line, e.tail, e.head);
            if let (Some(l), Some(at)) = (&e.label, label) {
                labels.push((l, at));
            }
        }
        // Over all the edges.
        for (l, at) in labels {
            let behind = if (0..self.g.groups.len()).any(|g| self.group_rect(g).contains(at)) { Ink::GroupFill } else { Ink::Paper };
            self.d.rect(Rect::around(at, l.w + 8., l.h + 2.), 3., Some(behind), None);
            self.d.label(l, at, Ink::Text);
        }
    }

    /// The edge as a fine polyline, cut where it meets the shapes at its ends.
    fn route_points(&self, i: usize) -> Vec<Point> {
        let e = &self.g.edges[i];
        let mut points: Vec<Point> = polyline(&self.l.routes[i].points).into_iter().map(|p| self.xy(p)).collect();
        points.dedup_by(|a, b| (a.x - b.x).abs() + (a.y - b.y).abs() < 0.01);
        if let End::Group(g) = e.to {
            leave(&mut points, self.group_rect(g));
        }
        points.reverse();
        if let End::Group(g) = e.from {
            leave(&mut points, self.group_rect(g));
        }
        points.reverse();
        for (end, first) in [(e.from, true), (e.to, false)] {
            if let End::Node(n) = end {
                self.meet_slant(&mut points, n, first);
            }
        }
        points
    }

    /// The left and right sides of slanted shapes and flags are not where their box ends.
    fn meet_slant(&self, points: &mut [Point], n: usize, first: bool) {
        if !self.g.direction.horizontal() || points.is_empty() {
            return;
        }
        let (_, h) = self.boxes[n];
        let c = self.node_center(n);
        let at = if first { 0 } else { points.len() - 1 };
        let left = points[at].x < c.x;
        let inset = match self.g.nodes[n].form {
            Form::LeanRight | Form::LeanLeft | Form::Trapezoid | Form::TrapezoidDown => slant(h) / 2.,
            Form::Flag if left => h / 2.,
            _ => 0.,
        };
        points[at].x += if left { inset } else { -inset };
    }

    /// An edge from a node to itself: out of its side and back.
    fn loop_points(&self, n: usize, label: Option<&Label>) -> (Vec<Point>, Option<Point>) {
        let (w, h) = self.boxes[n];
        let horizontal = self.g.direction.horizontal();
        let (across, along) = if horizontal { (h, w) } else { (w, h) };
        let half = (along / 4.).min(12.);
        // Where the shape's side is at that height.
        let side = match self.g.nodes[n].form {
            Form::Rhombus => across / 2. * (1. - 2. * half / along),
            Form::Circle | Form::DoubleCircle | Form::Start | Form::End => ((across / 2.).powi(2) - half * half).max(0.).sqrt(),
            _ => across / 2.,
        };
        let (ca, cl) = self.l.nodes[n];
        let points = (0..=CURVE_STEPS * 2)
            .map(|k| {
                let t = k as f32 / (CURVE_STEPS * 2) as f32;
                let s = 1. - t;
                // Control points 4/3 of the reach out: the curve goes 3/4 of the way to them.
                let out = 3. * s * t * (LOOP - 6.) * 4. / 3.;
                let along = (s * s * s + 3. * s * s * t * 1.8 - 3. * s * t * t * 1.8 - t * t * t) * -half;
                self.xy((ca + side + out, cl + along))
            })
            .collect();
        let at = label.map(|l| self.xy((ca + across / 2. + LOOP - 2. + if horizontal { l.h / 2. } else { l.w / 2. + 4. }, cl)));
        (points, at)
    }

    fn edge(&mut self, mut points: Vec<Point>, line: Line, tail: Tip, head: Tip) {
        tip_at(&mut self.d, &mut points, head, Ink::Line);
        points.reverse();
        tip_at(&mut self.d, &mut points, tail, Ink::Line);
        points.reverse();
        let Some((first, rest)) = points.split_first() else { return };
        let path = std::iter::once(Segment::Move(*first)).chain(rest.iter().map(|p| Segment::Line(*p))).collect();
        let stroke = Stroke { ink: Ink::Line, width: if line == Line::Thick { 3. } else { 1.4 }, dashed: line == Line::Dotted };
        self.d.path(path, None, Some(stroke));
    }

    fn nodes(&mut self) {
        for n in 0..self.g.nodes.len() {
            let node = &self.g.nodes[n];
            let (c, (w, h)) = (self.node_center(n), self.boxes[n]);
            let r = Rect::around(c, w, h);
            let (fill, stroke) = (Some(Ink::NodeFill), Stroke::new(Ink::NodeStroke, 1.2));
            let mut text = c;
            match node.form {
                Form::Rect => self.d.rect(r, 3., fill, stroke),
                Form::Round => self.d.rect(r, 9., fill, stroke),
                Form::Stadium => self.d.rect(r, h / 2., fill, stroke),
                Form::Subroutine => {
                    self.d.rect(r, 3., fill, stroke);
                    for x in [r.x + 7., r.right() - 7.] {
                        self.d.line(pt(x, r.y), pt(x, r.bottom()), stroke);
                    }
                }
                Form::Cylinder => {
                    text.y += CAP / 2.;
                    self.cylinder(r, fill, stroke);
                }
                Form::Circle => self.d.circle(c, w / 2., fill, stroke),
                Form::DoubleCircle => {
                    self.d.circle(c, w / 2., fill, stroke);
                    self.d.circle(c, w / 2. - 4., None, stroke);
                }
                Form::Flag => {
                    text.x += h / 4.;
                    let notch = pt(r.x + h / 2., c.y);
                    self.d.polygon(&[pt(r.x, r.y), pt(r.right(), r.y), pt(r.right(), r.bottom()), pt(r.x, r.bottom()), notch], fill, stroke);
                }
                Form::Rhombus => self.d.polygon(&[pt(c.x, r.y), pt(r.right(), c.y), pt(c.x, r.bottom()), pt(r.x, c.y)], fill, stroke),
                Form::Hexagon => {
                    let s = h * 0.32;
                    let (a, b) = (r.x + s, r.right() - s);
                    self.d.polygon(&[pt(a, r.y), pt(b, r.y), pt(r.right(), c.y), pt(b, r.bottom()), pt(a, r.bottom()), pt(r.x, c.y)], fill, stroke);
                }
                Form::LeanRight | Form::LeanLeft | Form::Trapezoid | Form::TrapezoidDown => {
                    let s = slant(h);
                    // How far each corner is in: top left, top right, bottom right, bottom left.
                    let [tl, tr, br, bl] = match node.form {
                        Form::LeanRight => [s, 0., s, 0.],
                        Form::LeanLeft => [0., s, 0., s],
                        Form::Trapezoid => [s, s, 0., 0.],
                        _ => [0., 0., s, s],
                    };
                    self.d.polygon(&[pt(r.x + tl, r.y), pt(r.right() - tr, r.y), pt(r.right() - br, r.bottom()), pt(r.x + bl, r.bottom())], fill, stroke);
                }
                Form::Start => self.d.circle(c, w / 2., Some(Ink::Line), None),
                Form::End => {
                    self.d.circle(c, w / 2. - 1., None, Stroke::new(Ink::Line, 1.6));
                    self.d.circle(c, w / 2. - 5., Some(Ink::Line), None);
                }
                Form::Bar => self.d.rect(r, 3., Some(Ink::Line), None),
                Form::Note => self.d.rect(r, 3., Some(Ink::NoteFill), Stroke::new(Ink::NoteStroke, 1.)),
            }
            if !matches!(node.form, Form::Start | Form::End | Form::Bar) {
                self.d.label(&node.label, text, Ink::Text);
            }
        }
    }

    fn cylinder(&mut self, r: Rect, fill: Option<Ink>, stroke: Option<Stroke>) {
        // Half an ellipse as two curves: 0.5523 of the radius to the control points.
        let k = 0.5523;
        let (rx, cx) = (r.w / 2., r.x + r.w / 2.);
        let half = |y: f32, dy: f32, right: bool| {
            let s = if right { 1. } else { -1. };
            [
                Segment::Curve(pt(cx - s * rx, y + dy * k), pt(cx - s * rx * k, y + dy), pt(cx, y + dy)),
                Segment::Curve(pt(cx + s * rx * k, y + dy), pt(cx + s * rx, y + dy * k), pt(cx + s * rx, y)),
            ]
        };
        let (top, bottom) = (r.y + CAP, r.bottom() - CAP);
        let mut body = vec![Segment::Move(pt(r.x, top))];
        body.extend(half(top, -CAP, true));
        body.push(Segment::Line(pt(r.right(), bottom)));
        body.extend(half(bottom, CAP, false));
        body.push(Segment::Close);
        self.d.path(body, fill, stroke);
        let mut rim = vec![Segment::Move(pt(r.x, top))];
        rim.extend(half(top, CAP, true));
        self.d.path(rim, None, stroke);
    }
}

const CURVE_STEPS: usize = 14;

/// Cuts the end of `points` that lies in `r`, down to where they last go into it. Points that
/// never are outside stay as they are.
fn leave(points: &mut Vec<Point>, r: Rect) {
    let Some(i) = points.iter().rposition(|p| !r.contains(*p)) else { return };
    let Some(&inside) = points.get(i + 1) else { return };
    let (mut a, mut b) = (points[i], inside);
    // Halving to well under a pixel.
    for _ in 0..16 {
        let m = pt((a.x + b.x) / 2., (a.y + b.y) / 2.);
        if r.contains(m) {
            b = m;
        } else {
            a = m;
        }
    }
    points.truncate(i + 1);
    points.push(b);
}
