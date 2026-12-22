//! `pie`: slices from the top, clockwise, and a legend with the shares.

use crate::scene::pt;
use crate::text::{clean, Label, Lines, BODY, SMALL};
use crate::{Align, Diagram, Error, Ink, Measure, Rect, Segment, Shape, Stroke};
use std::f32::consts::{PI, TAU};

const RADIUS: f32 = 110.;
const MAX_SLICES: usize = 40;

pub fn render(body: Lines, options: &str, measure: Measure) -> Result<Diagram, Error> {
    let mut show = false;
    let mut title = String::new();
    let mut slices: Vec<(String, f32)> = Vec::new();
    // `pie showData title Pets` may stand on the first line.
    let first = crate::text::line_of(body.text, body.at);
    for (n, s) in std::iter::once((first, options.trim())).chain(body.statements()) {
        let mut s = s;
        if let Some(rest) = s.strip_prefix("showData") {
            show = true;
            s = rest.trim();
        }
        if s.is_empty() || s.starts_with("accTitle") || s.starts_with("accDescr:") {
            continue;
        }
        if let Some(t) = s.strip_prefix("title") {
            title = clean(t);
            continue;
        }
        let slice = s.strip_prefix('"').and_then(|r| r.split_once('"')).and_then(|(name, value)| {
            let value: f32 = value.trim().strip_prefix(':')?.trim().parse().ok()?;
            (value.is_finite() && value > 0. && value < 1e12).then(|| (clean(name), value))
        });
        slices.push(slice.ok_or(Error::Line(n))?);
        if slices.len() > MAX_SLICES {
            return Err(Error::TooBig);
        }
    }
    let total: f32 = slices.iter().map(|s| s.1).sum();
    if slices.is_empty() {
        return Err(Error::Empty);
    }
    let rows: Vec<(Label, f32)> = slices
        .iter()
        .map(|(name, v)| {
            let text = if show { format!("{name} [{v}]") } else { name.clone() };
            (Label::new(&text, BODY, false, measure), *v)
        })
        .collect();
    let legend_h: f32 = rows.iter().map(|(l, _)| l.h + 8.).sum::<f32>() - 8.;
    let legend_w = rows.iter().map(|(l, _)| l.w).fold(0., f32::max) + 24.;
    let height = legend_h.max(RADIUS * 2.) + 24.;
    let c = pt(12. + RADIUS, height / 2.);
    let mut d = Diagram { width: 12. + RADIUS * 2. + 36. + legend_w + 8., height, shapes: Vec::new() };
    let mut angle = -PI / 2.;
    let mut shares = Vec::new();
    for (i, (_, v)) in rows.iter().enumerate() {
        let part = v / total;
        let sweep = part * TAU;
        let on = |a: f32, r: f32| pt(c.x + r * a.cos(), c.y + r * a.sin());
        let ink = Some(Ink::Series(i));
        let edge = Stroke::new(Ink::Paper, 1.5);
        if part > 0.9999 {
            d.circle(c, RADIUS, ink, None);
        } else {
            let mut path = vec![Segment::Move(c), Segment::Line(on(angle, RADIUS))];
            let steps = (sweep / (PI / 4.)).ceil().max(1.);
            let step = sweep / steps;
            let k = 4. / 3. * (step / 4.).tan() * RADIUS;
            for s in 0..steps as usize {
                let (a, b) = (angle + s as f32 * step, angle + (s + 1) as f32 * step);
                let (p, q) = (on(a, RADIUS), on(b, RADIUS));
                path.push(Segment::Curve(pt(p.x - k * a.sin(), p.y + k * a.cos()), pt(q.x + k * b.sin(), q.y - k * b.cos()), q));
            }
            path.push(Segment::Close);
            d.path(path, ink, edge);
        }
        if part >= 0.05 {
            shares.push((Label::new(&format!("{:.0}%", part * 100.), SMALL, true, measure), on(angle + sweep / 2., if part > 0.9999 { 0. } else { RADIUS * 0.7 })));
        }
        angle += sweep;
    }
    for (l, at) in shares {
        // On the paper color, so it reads on any slice.
        d.rect(Rect::around(at, l.w + 10., l.h + 2.), (l.h + 2.) / 2., Some(Ink::Paper), None);
        d.label(&l, at, Ink::Text);
    }
    let mut y = (height - legend_h) / 2.;
    let x = 12. + RADIUS * 2. + 36.;
    for (i, (l, _)) in rows.iter().enumerate() {
        d.rect(Rect { x, y: y + l.line_height() / 2. - 6., w: 12., h: 12. }, 3., Some(Ink::Series(i)), None);
        for (k, line) in l.lines.iter().enumerate() {
            let at = pt(x + 22., y + (k as f32 + 0.5) * l.line_height());
            d.shapes.push(Shape::Text { at, align: Align::Left, text: line.clone(), size: l.size, bold: false, ink: Ink::Text });
        }
        y += l.h + 8.;
    }
    if !title.is_empty() {
        d.add_title(&title, measure);
    }
    Ok(d)
}
